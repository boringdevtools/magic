//! Logging in through the console, the way the CLI does (apps/cli/src/auth.rs). Port of REF
//! `console_login.rs`, blocking.
//!
//! The console's `/auth/cli` page, once you are logged in there, posts a form with `token`, `state`
//! and `repo` to `http://localhost:<port>/callback` — a POST, so the token stays out of the
//! browser's history. The plugin listens on that port on the loopback interface only, for one
//! grant carrying the `state` it sent, and gives up after a few minutes. Older console builds
//! redirected with the same fields in the query; that is still read.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use palette_core::proto::{Effect, Item};

use crate::auth::token;
use crate::config::{Settings, is_repo_name};
use crate::gh::client::Client;
use crate::gh::paths::CONSOLE_URL;
use crate::plugin::{Cx, Req};

/// How long the browser has to come back before `login` gives up.
pub const TIMEOUT: Duration = Duration::from_secs(300);

/// What the console hands over.
#[derive(Debug, PartialEq)]
pub struct Grant {
    pub token: String,
    /// The repository selected in the console, if any.
    pub repo: Option<String>,
}

/// A loopback listener waiting for one grant.
pub struct Pending {
    listener: TcpListener,
    state: String,
}

/// 128 random bits, hex: ties the callback to this login and no other.
fn random_state() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("could not read randomness: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Pending {
    pub fn start() -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| format!("could not listen for the console: {e}"))?;
        Ok(Self {
            listener,
            state: random_state()?,
        })
    }

    pub fn port(&self) -> u16 {
        self.listener.local_addr().map(|a| a.port()).unwrap_or(0)
    }

    pub fn state(&self) -> &str {
        &self.state
    }

    /// The console page to open in the browser.
    pub fn url(&self) -> String {
        format!(
            "{CONSOLE_URL}/auth/cli?port={}&state={}",
            self.port(),
            self.state
        )
    }

    /// Serves requests until the grant arrives or `timeout` passes. Anything else (a favicon, a
    /// callback with another state) is answered and ignored.
    pub fn wait(self, timeout: Duration) -> Result<Grant, String> {
        self.wait_until(timeout, &|| false)
    }

    /// Like [`wait`](Self::wait), also giving up when `cancelled` turns true.
    pub fn wait_until(
        self,
        timeout: Duration,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Grant, String> {
        let deadline = Instant::now() + timeout;
        self.listener
            .set_nonblocking(true)
            .map_err(|e| e.to_string())?;
        while Instant::now() < deadline {
            if cancelled() {
                return Err("login cancelled".into());
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(grant) = serve(stream, &self.state) {
                        return Ok(grant);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(format!("login listener failed: {e}")),
            }
        }
        Err("No answer from the console within five minutes — try again".into())
    }
}

/// Where a callback leads.
#[derive(Debug, PartialEq)]
enum Callback {
    Grant(Grant),
    WrongState,
    NoToken,
    Unrelated,
}

/// A posted form is small; anything bigger is not the console's.
const MAX_BODY: usize = 16 * 1024;

/// `application/x-www-form-urlencoded` → key/value pairs (`+` = space, `%XX`).
fn form_decode(fields: &[u8]) -> Vec<(String, String)> {
    fn unescape(s: &[u8]) -> String {
        let mut out = Vec::with_capacity(s.len());
        let mut i = 0;
        while i < s.len() {
            match s[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < s.len() && hex(s[i + 1]).is_some() && hex(s[i + 2]).is_some() => {
                    out.push(hex(s[i + 1]).unwrap_or(0) * 16 + hex(s[i + 2]).unwrap_or(0));
                    i += 2;
                }
                b => out.push(b),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    fn hex(b: u8) -> Option<u8> {
        (b as char).to_digit(16).map(|d| d as u8)
    }
    fields
        .split(|&b| b == b'&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let mut it = kv.splitn(2, |&b| b == b'=');
            let k = it.next().unwrap_or_default();
            let v = it.next().unwrap_or_default();
            (unescape(k), unescape(v))
        })
        .collect()
}

/// Reads the callback's fields: from the body of `POST /callback`, or from the query of
/// `GET /callback?…`.
fn parse_request(method: &str, target: &str, body: &[u8], expected_state: &str) -> Callback {
    let fields = match (method, target) {
        ("POST", "/callback") => body,
        ("GET", _) => match target.strip_prefix("/callback?") {
            Some(query) => query.as_bytes(),
            None => return Callback::Unrelated,
        },
        _ => return Callback::Unrelated,
    };
    let (mut token, mut state, mut repo) = (None, None, None);
    for (key, value) in form_decode(fields) {
        match key.as_str() {
            "token" => token = Some(value),
            "state" => state = Some(value),
            "repo" => repo = Some(value),
            _ => {}
        }
    }
    if state.as_deref() != Some(expected_state) {
        return Callback::WrongState;
    }
    match token.filter(|t| !t.is_empty()) {
        Some(token) => Callback::Grant(Grant {
            token,
            repo: repo.filter(|r| !r.is_empty()),
        }),
        None => Callback::NoToken,
    }
}

const PAGE: &str = "<!doctype html><meta charset=utf-8><title>kaihuman palette</title>\
<body style=\"font:16px monospace;background:#0d0d0d;color:#e6e6e6;display:grid;place-items:center;height:90vh\">";

fn respond(mut stream: TcpStream, status: &str, message: &str) {
    let body =
        format!("{PAGE}<p>{message}</p><script>setTimeout(() => window.close(), 1500)</script>");
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// The request line's method and target, the headers' `Content-Length`, then that many bytes.
fn read_request(stream: &TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next()?.to_string(), parts.next()?.to_string());

    let mut length = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 || header.trim_end().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok()?;
        }
    }
    if length > MAX_BODY {
        return None;
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some((method, target, body))
}

fn serve(stream: TcpStream, expected_state: &str) -> Option<Grant> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Some((method, target, body)) = read_request(&stream) else {
        respond(stream, "400 Bad Request", "That request could not be read.");
        return None;
    };
    match parse_request(&method, &target, &body, expected_state) {
        Callback::Grant(grant) => {
            respond(
                stream,
                "200 OK",
                "The palette is logged in. You can close this tab.",
            );
            Some(grant)
        }
        Callback::WrongState => {
            respond(
                stream,
                "400 Bad Request",
                "This login link is not the one the palette opened.",
            );
            None
        }
        Callback::NoToken => {
            respond(
                stream,
                "400 Bad Request",
                "The console sent no token — are you logged in there?",
            );
            None
        }
        Callback::Unrelated => {
            respond(stream, "404 Not Found", "Nothing here.");
            None
        }
    }
}

/// Checks the token against the repository before storing anything. The repository is, in order:
/// the one asked for, the one the console had selected, the one in use. Never logs the token.
pub fn store_login(
    cx: &Cx,
    token: &str,
    requested: Option<String>,
    from_console: Option<String>,
) -> Result<String, String> {
    let mut settings = Settings::load(&cx.env);
    let repo = requested
        .or(from_console.filter(|r| is_repo_name(r)))
        .or_else(|| settings.repo())
        .ok_or("No repository to log in to — pass one: login --repo owner/name")?;
    Client::new(&cx.env.api, token, &repo).can_read_repo()?;
    token::store_token(cx.secrets.as_ref(), token)?;
    settings.use_repo(&repo, cx.now_ms());
    settings.save(&cx.env)?;
    Ok(format!("Logged in; the palette now works on {repo}."))
}

/// Opens the console's `/auth/cli` page (host `open_url` effect, `announce` gets the URL too) and
/// waits for it to hand the token back, then [`store_login`]s it.
pub fn login(
    cx: &Cx,
    requested: Option<String>,
    cancelled: &dyn Fn() -> bool,
    announce: &dyn Fn(&str),
) -> Result<String, String> {
    let pending = Pending::start()?;
    let url = pending.url();
    cx.effect(Effect::OpenUrl { url: url.clone() });
    announce(&url);
    let grant = pending.wait_until(TIMEOUT, cancelled)?;
    store_login(cx, &grant.token, requested, grant.repo)
}

/// The palette action "Log in with the kaihuman console": returns the success message.
/// Prefer [`console_login_req`] inside a request (cancel, no silent wait).
pub fn console_login(cx: &Cx) -> Result<String, String> {
    login(cx, None, &|| false, &|_| {})
}

/// [`console_login`] answering `req`: first a non-terminal row with the URL (so the host never
/// shows "not answering" and the person can open it by hand), then gives up on host `cancel`.
/// The caller sends the terminal message (`done` with the returned toast).
pub fn console_login_req(cx: &Cx, req: &Req) -> Result<String, String> {
    login(cx, None, &|| req.is_cancelled(), &|url| {
        let mut row = Item::new("login:url", "Waiting for the kaihuman console…");
        row.subtitle = Some(url.to_string());
        row.url = Some(url.to_string());
        req.items(vec![row], true);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_grant_the_console_posts_or_redirects_with() {
        assert_eq!(
            parse_request(
                "POST",
                "/callback",
                b"token=gho_abc&state=s1&repo=o%2Fr",
                "s1"
            ),
            Callback::Grant(Grant {
                token: "gho_abc".into(),
                repo: Some("o/r".into()),
            })
        );
        assert_eq!(
            parse_request("GET", "/callback?token=t&state=s1&repo=", b"", "s1"),
            Callback::Grant(Grant {
                token: "t".into(),
                repo: None,
            })
        );
    }

    #[test]
    fn form_decoding_handles_plus_percent_and_junk() {
        assert_eq!(
            form_decode(b"a=b+c%21&x&y=%zz%4"),
            vec![
                ("a".to_string(), "b c!".to_string()),
                ("x".into(), "".into()),
                ("y".into(), "%zz%4".into())
            ]
        );
    }

    #[test]
    fn refuses_a_callback_it_did_not_ask_for() {
        assert_eq!(
            parse_request("POST", "/callback", b"token=t&state=other", "s1"),
            Callback::WrongState
        );
        assert_eq!(
            parse_request("GET", "/callback?token=t", b"", "s1"),
            Callback::WrongState
        );
        assert_eq!(
            parse_request("POST", "/callback", b"state=s1", "s1"),
            Callback::NoToken
        );
        assert_eq!(
            parse_request("GET", "/favicon.ico", b"", "s1"),
            Callback::Unrelated
        );
        assert_eq!(
            parse_request("POST", "/elsewhere", b"token=t&state=s1", "s1"),
            Callback::Unrelated
        );
    }

    #[test]
    fn states_are_random_and_long() {
        let (a, b) = (random_state().unwrap(), random_state().unwrap());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }

    fn exchange(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    fn get(port: u16, path: &str) -> String {
        exchange(
            port,
            &format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        )
    }

    /// What a browser sends when the console's form submits.
    fn post(port: u16, body: &str) -> String {
        exchange(
            port,
            &format!(
                "POST /callback HTTP/1.1\r\nHost: localhost:{port}\r\n\
                 Content-Type: application/x-www-form-urlencoded\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
    }

    #[test]
    fn the_url_names_the_port_and_state() {
        let p = Pending::start().unwrap();
        assert_eq!(
            p.url(),
            format!(
                "https://app.kaihuman.com/auth/cli?port={}&state={}",
                p.port(),
                p.state()
            )
        );
    }

    #[test]
    fn still_takes_the_redirect_of_older_consoles() {
        let pending = Pending::start().unwrap();
        let (port, state) = (pending.port(), pending.state().to_string());
        let browser =
            std::thread::spawn(move || get(port, &format!("/callback?token=t&state={state}")));
        let grant = pending.wait(Duration::from_secs(10)).unwrap();
        assert_eq!(
            grant,
            Grant {
                token: "t".into(),
                repo: None
            }
        );
        assert!(browser.join().unwrap().starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn refuses_a_body_too_big_to_be_the_console_form() {
        let pending = Pending::start().unwrap();
        let (port, state) = (pending.port(), pending.state().to_string());
        let browser = std::thread::spawn(move || {
            // Declared, not sent: the length alone must get it refused.
            let refused = exchange(
                port,
                &format!(
                    "POST /callback HTTP/1.1\r\nContent-Length: {}\r\n\r\ntoken=t",
                    MAX_BODY + 1
                ),
            );
            let accepted = post(port, &format!("token=t&state={state}"));
            (refused, accepted)
        });
        pending.wait(Duration::from_secs(10)).unwrap();
        let (refused, accepted) = browser.join().unwrap();
        assert!(refused.starts_with("HTTP/1.1 400"));
        assert!(accepted.starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn waits_past_stray_requests_for_the_matching_grant() {
        let pending = Pending::start().unwrap();
        let (port, state) = (pending.port(), pending.state().to_string());
        let browser = std::thread::spawn(move || {
            let stray = get(port, "/favicon.ico");
            let forged = post(port, "token=evil&state=nope");
            let real = post(port, &format!("token=good&state={state}&repo=o%2Fr"));
            (stray, forged, real)
        });
        let grant = pending.wait(Duration::from_secs(10)).unwrap();
        let (stray, forged, real) = browser.join().unwrap();

        assert_eq!(
            grant,
            Grant {
                token: "good".into(),
                repo: Some("o/r".into())
            }
        );
        assert!(stray.starts_with("HTTP/1.1 404"));
        assert!(forged.starts_with("HTTP/1.1 400"));
        assert!(real.starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn gives_up_after_the_timeout_or_when_cancelled() {
        let error = Pending::start()
            .unwrap()
            .wait(Duration::from_millis(200))
            .unwrap_err();
        assert!(error.contains("No answer from the console"));
        let error = Pending::start()
            .unwrap()
            .wait_until(Duration::from_secs(10), &|| true)
            .unwrap_err();
        assert!(error.contains("cancelled"));
    }
}
