//! Tiny HTTP server: `/` viewer page, `/stream` MJPEG, `/frame.jpg` snapshot.

use super::mjpeg::{Hub, part_header, response, stream_header};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Page,
    Stream,
    Frame,
    Forbidden,
    NotFound,
}

/// Route a request line (`GET /path?k=token HTTP/1.1`).
pub fn route(request_line: &str, token: &str) -> Route {
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Route::NotFound;
    };
    if method != "GET" {
        return Route::NotFound;
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let ok = query.split('&').any(|kv| kv == format!("k={token}"));
    let r = match path {
        "/" | "/index.html" => Route::Page,
        "/stream" => Route::Stream,
        "/frame.jpg" => Route::Frame,
        _ => return Route::NotFound,
    };
    if ok { r } else { Route::Forbidden }
}

pub fn page(title: &str, token: &str) -> String {
    let t = html_escape(title);
    format!(
        "<!doctype html><html><head><meta charset=utf-8>\
<meta name=viewport content=\"width=device-width,initial-scale=1\"><title>{t}</title>\
<style>html,body{{margin:0;height:100%;background:#111;color:#aaa;font:13px sans-serif}}\
body{{display:flex;flex-direction:column}}header{{padding:4px 8px}}\
main{{flex:1;display:flex;align-items:center;justify-content:center;min-height:0}}\
img{{max-width:100%;max-height:100%;object-fit:contain}}</style></head>\
<body><header>magic share: {t} (read-only)</header><main>\
<img id=v src=\"/stream?k={token}\" alt=\"waiting for frames\"></main>\
<script>const v=document.getElementById('v');v.onerror=()=>setTimeout(()=>{{v.src='/stream?k={token}&t='+Date.now()}},1000);</script>\
</body></html>"
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn serve(listener: TcpListener, hub: Arc<Hub>, title: String, token: String) {
    for conn in listener.incoming().flatten() {
        let (hub, title, token) = (hub.clone(), title.clone(), token.clone());
        std::thread::spawn(move || {
            let _ = handle(conn, &hub, &title, &token);
        });
    }
}

fn handle(mut conn: TcpStream, hub: &Hub, title: &str, token: &str) -> std::io::Result<()> {
    conn.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut rd = BufReader::new(conn.try_clone()?);
    let mut line = String::new();
    rd.read_line(&mut line)?;
    // drain headers (bounded)
    let mut h = String::new();
    for _ in 0..100 {
        h.clear();
        if rd.read_line(&mut h)? == 0 || h == "\r\n" || h == "\n" {
            break;
        }
    }
    let _ = conn.set_nodelay(true);
    match route(&line, token) {
        Route::Page => conn.write_all(&response(
            "200 OK",
            "text/html; charset=utf-8",
            page(title, token).as_bytes(),
        )),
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
        assert_eq!(route("", "abc"), Route::NotFound);
    }

    #[test]
    fn page_escapes() {
        let p = page("<a&b>", "tok");
        assert!(p.contains("&lt;a&amp;b&gt;"));
        assert!(p.contains("/stream?k=tok"));
    }

    #[test]
    fn end_to_end_stream() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let hub = Arc::new(Hub::default());
        let h2 = hub.clone();
        std::thread::spawn(move || serve(l, h2, "t".into(), "k1".into()));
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
}
