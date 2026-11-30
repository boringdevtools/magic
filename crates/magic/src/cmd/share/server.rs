//! Tiny HTTP server: `/` viewer page, `/stream` MJPEG, `/frame.jpg` snapshot,
//! `POST /input` browser input (interactive mode only).

use super::input::{self, Inject};
use super::mjpeg::{Hub, part_header, response, stream_header};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Page,
    Stream,
    Frame,
    Input,
    Forbidden,
    NotFound,
}

/// Route a request line (`GET /path?k=token HTTP/1.1`).
pub fn route(request_line: &str, token: &str) -> Route {
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Route::NotFound;
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let ok = query.split('&').any(|kv| kv == format!("k={token}"));
    let r = match (method, path) {
        ("GET", "/" | "/index.html") => Route::Page,
        ("GET", "/stream") => Route::Stream,
        ("GET", "/frame.jpg") => Route::Frame,
        ("POST", "/input") => Route::Input,
        _ => return Route::NotFound,
    };
    if ok { r } else { Route::Forbidden }
}

pub fn page(title: &str, token: &str, control: bool) -> String {
    let t = html_escape(title);
    let (mode, js) = if control {
        ("interactive: click the image to control it", CONTROL_JS)
    } else {
        ("read-only", "")
    };
    format!(
        "<!doctype html><html><head><meta charset=utf-8>\
<meta name=viewport content=\"width=device-width,initial-scale=1\"><title>{t}</title>\
<style>html,body{{margin:0;height:100%;background:#111;color:#aaa;font:13px sans-serif}}\
body{{display:flex;flex-direction:column}}header{{padding:4px 8px}}\
main{{flex:1;display:flex;align-items:center;justify-content:center;min-height:0;outline:none}}\
main:focus img{{outline:2px solid #4a8}}\
img{{max-width:100%;max-height:100%;object-fit:contain;user-select:none;touch-action:none}}</style></head>\
<body><header>magic share: {t} ({mode})</header><main id=m tabindex=0>\
<img id=v draggable=false src=\"/stream?k={token}\" alt=\"waiting for frames\"></main>\
<script>const K='{token}',v=document.getElementById('v');\
v.onerror=()=>setTimeout(()=>{{v.src='/stream?k='+K+'&t='+Date.now()}},1000);{js}</script>\
</body></html>"
    )
}

/// Viewer input capture: pointer/wheel/keys -> batched `POST /input` lines (see `input.rs`).
const CONTROL_JS: &str = r#"
const m=document.getElementById('m');let q=[],busy=false,last='0 0';const keys=new Map(),btns=new Set();
const pt=e=>{const r=v.getBoundingClientRect(),c=x=>Math.min(1,Math.max(0,x)).toFixed(5);
return last=c((e.clientX-r.left)/r.width)+' '+c((e.clientY-r.top)/r.height)};
const send=l=>{if(l[0]==='m'&&q.length&&q[q.length-1][0]==='m')q[q.length-1]=l;else q.push(l);flush()};
const flush=()=>{if(busy||!q.length)return;busy=true;const b=q.join('\n');q=[];
fetch('/input?k='+K,{method:'POST',body:b}).catch(()=>{}).finally(()=>{busy=false;setTimeout(flush,15)})};
v.addEventListener('pointermove',e=>send('m '+pt(e)));
v.addEventListener('pointerdown',e=>{e.preventDefault();m.focus();v.setPointerCapture(e.pointerId);btns.add(e.button);send('d '+e.button+' '+pt(e))});
v.addEventListener('pointerup',e=>{e.preventDefault();btns.delete(e.button);send('u '+e.button+' '+pt(e))});
v.addEventListener('contextmenu',e=>e.preventDefault());
v.addEventListener('wheel',e=>{e.preventDefault();const f=e.deltaMode===1?40:e.deltaMode===2?800:1;
send('m '+pt(e));send('w '+(e.deltaX*f).toFixed(1)+' '+(e.deltaY*f).toFixed(1))},{passive:false});
const key=(d,e)=>{if(e.isComposing)return;e.preventDefault();const id=e.code||e.key;let k=e.key;
if(d)keys.set(id,k);else if(keys.has(id)){k=keys.get(id);keys.delete(id)}
send((d?'kd ':'ku ')+(e.code||'-')+' '+k)};
m.addEventListener('keydown',e=>key(true,e));m.addEventListener('keyup',e=>key(false,e));
const release=()=>{for(const[c,k]of keys)send('ku '+(c||'-')+' '+k);keys.clear();for(const b of btns)send('u '+b+' '+last);btns.clear()};
m.addEventListener('blur',release);window.addEventListener('blur',release);
"#;

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Shared input backend; `None` = read-only share.
pub type Control = Option<Arc<Mutex<Box<dyn Inject>>>>;

pub fn serve(listener: TcpListener, hub: Arc<Hub>, title: String, token: String, control: Control) {
    for conn in listener.incoming().flatten() {
        let (hub, title, token, control) =
            (hub.clone(), title.clone(), token.clone(), control.clone());
        std::thread::spawn(move || {
            let _ = handle(conn, &hub, &title, &token, control.as_deref());
        });
    }
}

fn handle(
    mut conn: TcpStream,
    hub: &Hub,
    title: &str,
    token: &str,
    control: Option<&Mutex<Box<dyn Inject>>>,
) -> std::io::Result<()> {
    conn.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut rd = BufReader::new(conn.try_clone()?);
    let mut line = String::new();
    rd.read_line(&mut line)?;
    // read headers (bounded)
    let mut h = String::new();
    let mut len = 0usize;
    for _ in 0..100 {
        h.clear();
        if rd.read_line(&mut h)? == 0 || h == "\r\n" || h == "\n" {
            break;
        }
        if let Some((k, v)) = h.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse().unwrap_or(usize::MAX);
        }
    }
    let _ = conn.set_nodelay(true);
    match route(&line, token) {
        Route::Page => conn.write_all(&response(
            "200 OK",
            "text/html; charset=utf-8",
            page(title, token, control.is_some()).as_bytes(),
        )),
        Route::Input => {
            let Some(ctl) = control else {
                return conn.write_all(&response(
                    "403 Forbidden",
                    "text/plain",
                    b"read-only share (start with --control)",
                ));
            };
            if len > input::MAX_BODY {
                return conn.write_all(&response(
                    "413 Payload Too Large",
                    "text/plain",
                    b"too large",
                ));
            }
            let mut body = vec![0u8; len];
            rd.read_exact(&mut body)?;
            let res = std::str::from_utf8(&body)
                .map_err(anyhow::Error::from)
                .and_then(input::parse);
            match res {
                Ok(evs) => {
                    let r = ctl.lock().unwrap_or_else(|p| p.into_inner()).inject(&evs);
                    match r {
                        Ok(()) => conn.write_all(&response("204 No Content", "text/plain", b"")),
                        Err(e) => {
                            eprintln!("share: input: {e:#}");
                            conn.write_all(&response(
                                "500 Internal Server Error",
                                "text/plain",
                                format!("{e:#}").as_bytes(),
                            ))
                        }
                    }
                }
                Err(e) => conn.write_all(&response(
                    "400 Bad Request",
                    "text/plain",
                    format!("{e:#}").as_bytes(),
                )),
            }
        }
        Route::Frame => match hub.latest() {
            Some(f) => conn.write_all(&response("200 OK", "image/jpeg", &f)),
            None => conn.write_all(&response(
                "503 Service Unavailable",
                "text/plain",
                b"no frame yet",
            )),
        },
        Route::Stream => {
            conn.write_all(stream_header().as_bytes())?;
            let mut seq = 0;
            loop {
                match hub.wait_newer(seq, Duration::from_secs(5)) {
                    Err(()) => return Ok(()),
                    Ok(None) => continue,
                    Ok(Some((s, f))) => {
                        seq = s;
                        conn.write_all(part_header(f.len()).as_bytes())?;
                        conn.write_all(&f)?;
                        conn.write_all(b"\r\n")?;
                    }
                }
            }
        }
        Route::Forbidden => conn.write_all(&response("403 Forbidden", "text/plain", b"bad key")),
        Route::NotFound => conn.write_all(&response("404 Not Found", "text/plain", b"not found")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn routes() {
        assert_eq!(route("GET /?k=abc HTTP/1.1\r\n", "abc"), Route::Page);
        assert_eq!(
            route("GET /stream?t=1&k=abc HTTP/1.1", "abc"),
            Route::Stream
        );
        assert_eq!(route("GET /frame.jpg?k=abc HTTP/1.1", "abc"), Route::Frame);
        assert_eq!(
            route("GET /stream?k=abcd HTTP/1.1", "abc"),
            Route::Forbidden
        );
        assert_eq!(route("GET /stream HTTP/1.1", "abc"), Route::Forbidden);
        assert_eq!(route("GET /x?k=abc HTTP/1.1", "abc"), Route::NotFound);
        assert_eq!(route("POST /?k=abc HTTP/1.1", "abc"), Route::NotFound);
        assert_eq!(route("POST /input?k=abc HTTP/1.1", "abc"), Route::Input);
        assert_eq!(route("POST /input?k=x HTTP/1.1", "abc"), Route::Forbidden);
        assert_eq!(route("GET /input?k=abc HTTP/1.1", "abc"), Route::NotFound);
        assert_eq!(route("", "abc"), Route::NotFound);
    }

    #[test]
    fn page_escapes() {
        let p = page("<a&b>", "tok", false);
        assert!(p.contains("&lt;a&amp;b&gt;"));
        assert!(p.contains("/stream?k='+K") && p.contains("const K='tok'"));
        assert!(p.contains("read-only") && !p.contains("/input"));
        let p = page("t", "tok", true);
        assert!(p.contains("interactive") && p.contains("/input?k="));
    }

    #[test]
    fn end_to_end_stream() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let hub = Arc::new(Hub::default());
        let h2 = hub.clone();
        std::thread::spawn(move || serve(l, h2, "t".into(), "k1".into(), None));
        let mut c = TcpStream::connect(addr).unwrap();
        c.write_all(b"GET /stream?k=k1 HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        // publish until the viewer receives a part
        let pub_hub = hub.clone();
        let t = std::thread::spawn(move || {
            for _ in 0..50 {
                pub_hub.publish(vec![0xFF, 0xD8, 7, 0xFF, 0xD9]);
                std::thread::sleep(Duration::from_millis(20));
            }
            pub_hub.close();
        });
        let mut got = Vec::new();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = c.read_to_end(&mut got);
        t.join().unwrap();
        let s = String::from_utf8_lossy(&got);
        assert!(s.starts_with("HTTP/1.1 200 OK"), "{s}");
        assert!(s.contains("--magicframe\r\nContent-Type: image/jpeg\r\nContent-Length: 5"));
    }

    #[derive(Default)]
    struct Rec(Arc<Mutex<Vec<input::Event>>>);
    impl Inject for Rec {
        fn inject(&mut self, evs: &[input::Event]) -> anyhow::Result<()> {
            self.0.lock().unwrap().extend_from_slice(evs);
            Ok(())
        }
    }

    fn post(addr: std::net::SocketAddr, key: &str, body: &str) -> String {
        post_len(addr, key, body, body.len())
    }

    fn post_len(addr: std::net::SocketAddr, key: &str, body: &str, len: usize) -> String {
        let mut c = TcpStream::connect(addr).unwrap();
        write!(
            c,
            "POST /input?k={key} HTTP/1.1\r\nHost: x\r\nContent-Length: {len}\r\n\r\n{body}"
        )
        .unwrap();
        let mut got = String::new();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = c.read_to_string(&mut got);
        got.lines().next().unwrap_or_default().to_string()
    }

    fn spawn(control: Control) -> std::net::SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let hub = Arc::new(Hub::default());
        std::thread::spawn(move || serve(l, hub, "t".into(), "k1".into(), control));
        addr
    }

    #[test]
    fn input_endpoint() {
        let rec = Rec::default();
        let seen = rec.0.clone();
        let addr = spawn(Some(Arc::new(Mutex::new(Box::new(rec)))));
        assert_eq!(
            post(addr, "k1", "m 0.5 0.5\nkd KeyA a"),
            "HTTP/1.1 204 No Content"
        );
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert_eq!(post(addr, "bad", "m 0 0"), "HTTP/1.1 403 Forbidden");
        assert_eq!(post(addr, "k1", "zzz"), "HTTP/1.1 400 Bad Request");
        assert_eq!(
            post_len(addr, "k1", "", input::MAX_BODY + 1),
            "HTTP/1.1 413 Payload Too Large"
        );
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn input_rejected_when_read_only() {
        let addr = spawn(None);
        assert_eq!(post(addr, "k1", "m 0 0"), "HTTP/1.1 403 Forbidden");
    }
}
