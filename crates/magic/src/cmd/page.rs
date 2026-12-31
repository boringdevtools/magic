//! A web page for one person on this computer (`magic settings`, `magic search`), and the HTTP below it. Other sites in the browser and other computers get nothing: the port is bound to
//! 127.0.0.1, `Host` and `Origin` have to be this address, and the page has a key that no URL carries.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use super::common::which;
pub use super::settings::docs::No;

const HEAD_MAX: usize = 16 * 1024;
const BODY_MAX: usize = 1024 * 1024;
const CONNECTIONS: usize = 32;
const WAIT: Duration = Duration::from_secs(10);

/// Path, kind and content.
pub type Files = &'static [(&'static str, &'static str, &'static str)];

pub trait Api: Send + Sync + 'static {
    /// `None`: there is no such call. `gone` tells whether the page still waits for the answer.
    fn call(&self, path: &str, body: Json, gone: &dyn Fn() -> bool) -> Option<Result<Json, No>>;
}

pub struct Server<A> {
    listener: TcpListener,
    state: Arc<State<A>>,
}

struct State<A> {
    door: Arc<Door>,
    files: Files,
    api: A,
    open: AtomicUsize,
}

/// Lets pages in, each with an address that works once.
pub struct Door {
    port: u16,
    key: String,
    codes: Mutex<Vec<String>>,
    last: Mutex<Instant>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn random() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("system randomness");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Takes as long for a wrong key as for a right one.
fn equal(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |all, (a, b)| all | (a ^ b))
            == 0
}

impl Door {
    /// The address that opens the page, once; `search` is what to look for.
    pub fn url(&self, search: &str) -> String {
        let code = random();
        let mut codes = lock(&self.codes);
        // Of windows that never came up.
        if codes.len() > 7 {
            codes.remove(0);
        }
        codes.push(code.clone());
        let search: String = search
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() {
                    char::from(b).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        let search = if search.is_empty() {
            search
        } else {
            format!("&q={search}")
        };
        format!("http://127.0.0.1:{}/#c={code}{search}", self.port)
    }
}

impl<A: Api> Server<A> {
    /// Port 0 is any free one.
    pub fn bind(api: A, files: Files, port: u16) -> io::Result<Server<A>> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let door = Door {
            port: listener.local_addr()?.port(),
            key: random(),
            codes: Mutex::default(),
            last: Mutex::new(Instant::now()),
        };
        let state = State {
            door: Arc::new(door),
            files,
            api,
            open: AtomicUsize::new(0),
        };
        Ok(Server {
            listener,
            state: Arc::new(state),
        })
    }

    pub fn door(&self) -> Arc<Door> {
        self.state.door.clone()
    }

    /// Answers until no page has asked for anything for `idle`.
    pub fn run(self, idle: Option<Duration>) -> io::Result<()> {
        if let Some(idle) = idle {
            let door = self.door();
            thread::spawn(move || {
                let mut awake = true;
                while awake {
                    thread::sleep(idle.min(Duration::from_secs(5)));
                    if lock(&door.last).elapsed() >= idle {
                        // Wakes the loop below.
                        awake = TcpStream::connect((Ipv4Addr::LOCALHOST, door.port)).is_ok();
                    }
                }
            });
        }
        for stream in self.listener.incoming() {
            if idle.is_some_and(|idle| lock(&self.state.door.last).elapsed() >= idle) {
                return Ok(());
            }
            let Ok(stream) = stream else {
                thread::sleep(Duration::from_millis(100));
                continue;
            };
            let state = self.state.clone();
            if state.open.fetch_add(1, Ordering::SeqCst) >= CONNECTIONS {
                state.open.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            thread::spawn(move || {
                let _ = serve(&state, stream);
                state.open.fetch_sub(1, Ordering::SeqCst);
            });
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Request {
    method: String,
    path: String,
    host: String,
    origin: Option<String>,
    site: Option<String>,
    key: String,
    body: Vec<u8>,
}

struct Answer {
    status: &'static str,
    kind: &'static str,
    body: Vec<u8>,
}

fn answer(status: &'static str, body: &Json) -> Answer {
    Answer {
        status,
        kind: "application/json",
        body: body.to_string().into_bytes(),
    }
}

fn no(status: &'static str, why: &str) -> Answer {
    answer(status, &json!({ "error": why }))
}

fn serve<A: Api>(state: &State<A>, mut stream: TcpStream) -> io::Result<()> {
    stream.set_read_timeout(Some(WAIT))?;
    stream.set_write_timeout(Some(WAIT))?;
    let answer = match read(&mut stream)? {
        Ok(request) => {
            // The page sends nothing more, so all that can still come is the end.
            let gone = || {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(1)));
                matches!(stream.peek(&mut [0]), Ok(0))
            };
            respond(state, &request, &gone)
        }
        Err(status) => no(status, "bad request"),
    };
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; \
         base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\nX-Frame-Options: DENY\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Resource-Policy: same-origin\r\n\
         Cross-Origin-Opener-Policy: same-origin\r\n\r\n",
        answer.status,
        answer.kind,
        answer.body.len(),
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&answer.body)?;
    stream.shutdown(Shutdown::Write)
}

/// `Err` inside is the status of a request that makes no sense.
fn read(stream: &mut impl Read) -> io::Result<Result<Request, &'static str>> {
    const BAD: &str = "400 Bad Request";
    let deadline = Instant::now() + WAIT;
    let mut all = Vec::new();
    let mut part = [0u8; 8192];
    let mut more = |all: &mut Vec<u8>| -> io::Result<()> {
        if Instant::now() > deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match stream.read(&mut part)? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            n => {
                all.extend_from_slice(&part[..n]);
                Ok(())
            }
        }
    };
    let end = loop {
        if let Some(at) = all.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        if all.len() > HEAD_MAX {
            return Ok(Err("431 Request Header Fields Too Large"));
        }
        more(&mut all)?;
    };
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut head = httparse::Request::new(&mut headers);
    let mut request = Request::default();
    if !matches!(head.parse(&all[..end]), Ok(httparse::Status::Complete(_))) {
        return Ok(Err(BAD));
    }
    request.method = head.method.unwrap_or_default().into();
    request.path = head
        .path
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default()
        .into();
    let mut length = 0;
    for header in head.headers.iter() {
        let Ok(text) = std::str::from_utf8(header.value) else {
            return Ok(Err(BAD));
        };
        match header.name.to_ascii_lowercase().as_str() {
            // Two of them could be read differently elsewhere.
            "host" if !request.host.is_empty() => return Ok(Err(BAD)),
            "host" => request.host = text.into(),
            "origin" => request.origin = Some(text.into()),
            "sec-fetch-site" => request.site = Some(text.into()),
            "x-magic-key" => request.key = text.into(),
            "transfer-encoding" => return Ok(Err("411 Length Required")),
            "content-length" => match text.parse() {
                Ok(n) if n <= BODY_MAX => length = n,
                Ok(_) => return Ok(Err("413 Content Too Large")),
                Err(_) => return Ok(Err(BAD)),
            },
            _ => {}
        }
    }
    while all.len() < end + length {
        more(&mut all)?;
    }
    request.body = all[end..end + length].to_vec();
    Ok(Ok(request))
}

fn respond<A: Api>(state: &State<A>, request: &Request, gone: &dyn Fn() -> bool) -> Answer {
    let door = &state.door;
    let hosts = ["127.0.0.1", "localhost"].map(|h| format!("{h}:{}", door.port));
    // A name of another site may point to 127.0.0.1 too.
    if !hosts.contains(&request.host) {
        return no("403 Forbidden", "wrong address");
    }
    let foreign = request
        .origin
        .as_ref()
        .is_some_and(|o| *o != format!("http://{}", request.host))
        || request
            .site
            .as_ref()
            .is_some_and(|s| s != "same-origin" && s != "none");
    if let Some((_, kind, text)) = state.files.iter().find(|p| p.0 == request.path) {
        // Someone may come here from a link; there is nothing of theirs in the page itself.
        return match request.method.as_str() {
            "GET" => Answer {
                status: "200 OK",
                kind,
                body: text.as_bytes().to_vec(),
            },
            _ => no("405 Method Not Allowed", "only GET"),
        };
    }
    if foreign {
        return no("403 Forbidden", "not from another site");
    }
    if request.method != "POST" {
        return no("405 Method Not Allowed", "only POST");
    }
    let Ok(body) = serde_json::from_slice::<Json>(&request.body) else {
        return no("400 Bad Request", "no JSON");
    };
    if request.path == "/api/start" {
        let mut codes = lock(&door.codes);
        let given = body["code"].as_str().unwrap_or_default();
        let Some(at) = codes.iter().position(|c| equal(c, given)) else {
            return no("403 Forbidden", "this address was used already");
        };
        codes.remove(at);
        *lock(&door.last) = Instant::now();
        return answer("200 OK", &json!({ "key": door.key }));
    }
    if !equal(&request.key, &door.key) {
        return no("403 Forbidden", "no key");
    }
    *lock(&door.last) = Instant::now();
    if request.path == "/api/alive" {
        return answer("200 OK", &json!({}));
    }
    let Some(done) = state.api.call(&request.path, body, gone) else {
        return no("404 Not Found", "nothing here");
    };
    match done {
        Ok(done) => answer("200 OK", &done),
        Err(No::Bad(why)) => no("400 Bad Request", &why),
        Err(No::Changed) => no("409 Conflict", "the file has changed in the meantime"),
    }
}

/// `~/.local/bin` too: a shortcut may run without it in PATH.
pub fn cospace() -> Option<PathBuf> {
    let local = || {
        let file = PathBuf::from(std::env::var_os("HOME")?).join(".local/bin/cospace");
        file.is_file().then_some(file)
    };
    which("cospace").or_else(local)
}

/// Programs that show an address, best first: a window of its own if a browser can do that.
fn browsers(url: &str) -> Vec<(PathBuf, Vec<String>)> {
    let app = format!("--app={url}");
    let mut ways = Vec::new();
    let desktop = magic_sys::cospace::detect();
    ways.extend(
        cospace()
            .filter(|_| desktop)
            .map(|p| (p, vec!["browser".into(), app.clone()])),
    );
    for name in [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
    ] {
        ways.extend(which(name).map(|p| (p, vec![app.clone()])));
    }
    for name in ["xdg-open", "open"] {
        ways.extend(which(name).map(|p| (p, vec![url.to_owned()])));
    }
    ways
}

pub fn can_open() -> bool {
    !browsers("").is_empty()
}

pub fn open(url: &str) -> bool {
    use std::os::unix::process::CommandExt;
    browsers(url).into_iter().any(|(program, args)| {
        let child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn();
        // Waited for, or it stays as a zombie of a server that goes on for hours.
        child.map(|mut c| thread::spawn(move || c.wait())).is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::settings::docs::Places;
    use crate::cmd::settings::session::Session;
    use crate::cmd::settings::{PAGE, Settings};

    fn start(dir: &std::path::Path) -> (u16, String) {
        let places = Places {
            home: dir.into(),
            config: dir.join("config"),
            data: dir.join("data"),
            state: dir.join("state"),
            cospace: None,
        };
        let server = Server::bind(Settings::new(Session::new(places)), PAGE, 0).unwrap();
        let (port, url) = (server.door().port, server.door().url("a b"));
        thread::spawn(move || server.run(None));
        (port, url)
    }

    fn ask(port: u16, request: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut all = String::new();
        stream.read_to_string(&mut all).unwrap();
        (all.split(' ').nth(1).unwrap().parse().unwrap(), all)
    }

    fn post(port: u16, path: &str, headers: &str, body: &str) -> (u16, Json) {
        let host = if headers.contains("Host:") {
            String::new()
        } else {
            format!("Host: 127.0.0.1:{port}\r\n")
        };
        let (status, all) = ask(
            port,
            &format!(
                "POST {path} HTTP/1.1\r\n{host}{headers}Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        );
        (
            status,
            serde_json::from_str(all.split_once("\r\n\r\n").unwrap().1).unwrap(),
        )
    }

    #[test]
    fn only_the_page_with_the_key_gets_in() {
        let dir = tempfile::tempdir().unwrap();
        let (port, url) = start(dir.path());
        assert!(url.ends_with("&q=a%20b"), "{url}");
        let (status, page) = ask(
            port,
            &format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"),
        );
        assert!(status == 200 && page.contains("frame-ancestors 'none'") && page.contains("<html"));
        assert_eq!(
            ask(port, "GET / HTTP/1.1\r\nHost: evil.example\r\n\r\n").0,
            403
        );
        assert_eq!(ask(port, "GET / HTTP/1.1\r\n\r\n").0, 403);
        assert_eq!(post(port, "/api/all", "", "{}").0, 403);
        assert_eq!(post(port, "/api/start", "", r#"{"code":"x"}"#).0, 403);
        let code = url.split_once("#c=").unwrap().1.split('&').next().unwrap();
        let body = json!({ "code": code }).to_string();
        assert_eq!(
            post(port, "/api/start", "Origin: http://evil.example\r\n", &body).0,
            403
        );
        let (status, key) = post(port, "/api/start", "", &body);
        assert_eq!(status, 200);
        assert_eq!(post(port, "/api/start", "", &body).0, 403, "only once");
        let key = format!("X-Magic-Key: {}\r\n", key["key"].as_str().unwrap());
        let (status, all) = post(port, "/api/all", &key, "{}");
        assert!(status == 200 && all["docs"]["shot"].is_object());
        for bad in [
            "Origin: http://evil.example\r\n",
            "Origin: null\r\n",
            "Sec-Fetch-Site: cross-site\r\n",
            "Sec-Fetch-Site: same-site\r\n",
        ] {
            assert_eq!(
                post(port, "/api/all", &format!("{key}{bad}"), "{}").0,
                403,
                "{bad}"
            );
        }
        assert_eq!(
            post(
                port,
                "/api/all",
                &format!("{key}Host: evil.example:{port}\r\n"),
                "{}"
            )
            .0,
            403
        );
        let own =
            format!("{key}Origin: http://127.0.0.1:{port}\r\nSec-Fetch-Site: same-origin\r\n");
        assert_eq!(post(port, "/api/alive", &own, "{}").0, 200);
        assert_eq!(
            ask(
                port,
                &format!("GET /api/all HTTP/1.1\r\nHost: localhost:{port}\r\n{key}\r\n")
            )
            .0,
            405
        );
    }

    #[test]
    fn what_is_wrong_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let (port, url) = start(dir.path());
        let code = url.split_once("#c=").unwrap().1.split('&').next().unwrap();
        let (_, key) = post(port, "/api/start", "", &json!({ "code": code }).to_string());
        let key = format!("X-Magic-Key: {}\r\n", key["key"].as_str().unwrap());
        let edit = |value: Json, was: Json| {
            let body = json!({ "doc": "shot", "path": ["width"], "op": "set", "value": value, "was": was });
            post(port, "/api/edit", &key, &body.to_string())
        };
        let (status, bad) = edit(json!(99), json!(null));
        assert!(
            status == 400 && bad["error"].as_str().unwrap().contains("width"),
            "{bad}"
        );
        assert_eq!(edit(json!(9), json!(1)).0, 409);
        assert_eq!(edit(json!(9), json!(null)).0, 200);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config/magic/shot.toml")).unwrap(),
            "width = 9\n"
        );
        assert_eq!(post(port, "/api/edit", &key, "{}").0, 400);
        assert_eq!(post(port, "/api/nope", &key, "{}").0, 404);
        assert_eq!(post(port, "/api/all", &key, "no").0, 400);
        let big = format!(
            "POST /api/all HTTP/1.1\r\nHost: localhost:{port}\r\nContent-Length: 9999999\r\n\r\n"
        );
        assert_eq!(ask(port, &big).0, 413);
    }

    #[test]
    fn it_ends_when_no_page_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let places = Places {
            home: dir.path().into(),
            config: dir.path().into(),
            data: dir.path().into(),
            state: dir.path().into(),
            cospace: None,
        };
        let server = Server::bind(Settings::new(Session::new(places)), PAGE, 0).unwrap();
        server.run(Some(Duration::from_millis(50))).unwrap();
    }
}
