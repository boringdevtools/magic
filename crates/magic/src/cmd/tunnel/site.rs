//! What a visitor talks to: TLS and HTTP end here, on this computer, and requests go on to the
//! one port that is shared.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{HeaderMap, HeaderName, HeaderValue};
use hyper::{Request, Response, StatusCode, Uri};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use tokio::io::DuplexStream;
use tokio::net::TcpStream;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_rustls::TlsAcceptor;
use zeroize::Zeroizing;

use super::headers::{self, Gate, Site, Visit};

/// Requests and sockets at once.
pub const MAX_REQUESTS: usize = 256;
const HANDSHAKE: Duration = Duration::from_secs(15);

type Body = BoxBody<Bytes, hyper::Error>;

pub struct Door {
    pub tls: Arc<rustls::ServerConfig>,
    pub site: Site,
    pub port: u16,
    pub key: Option<Zeroizing<String>>,
    /// One line per request on stderr.
    pub log: bool,
    pub room: Arc<Semaphore>,
}

/// One connection of a visitor, from the first byte of TLS on.
pub async fn visitor(door: Arc<Door>, line: DuplexStream, ip: String) {
    let accept = TlsAcceptor::from(door.tls.clone()).accept(line);
    let Ok(Ok(tls)) = tokio::time::timeout(HANDSHAKE, accept).await else {
        return;
    };
    let two = tls.get_ref().1.alpn_protocol() == Some(b"h2");
    let service = hyper::service::service_fn(move |request| {
        let (door, ip) = (door.clone(), ip.clone());
        async move { Ok::<_, std::convert::Infallible>(answer(&door, ip, request).await) }
    });
    if two {
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .timer(TokioTimer::new())
            .max_concurrent_streams(100)
            .serve_connection(TokioIo::new(tls), service)
            .await;
    } else {
        let _ = hyper::server::conn::http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(Duration::from_secs(60))
            .serve_connection(TokioIo::new(tls), service)
            .with_upgrades()
            .await;
    }
}

fn plain(status: StatusCode, text: &'static str) -> Response<Body> {
    let body = Full::new(Bytes::from_static(text.as_bytes()))
        .map_err(|e| match e {})
        .boxed();
    let mut r = Response::new(body);
    *r.status_mut() = status;
    let h = r.headers_mut();
    h.insert(
        "content-type",
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    h.insert("cache-control", HeaderValue::from_static("no-store"));
    r
}

async fn answer(door: &Door, ip: String, request: Request<Incoming>) -> Response<Body> {
    let began = Instant::now();
    let host = request
        .uri()
        .authority()
        .map(|a| a.as_str().to_owned())
        .or_else(|| Some(request.headers().get("host")?.to_str().ok()?.to_owned()));
    let want = door.site.public_host();
    let same = host.is_some_and(|h| {
        let h = h.to_ascii_lowercase();
        h == want || h.strip_suffix(":443") == Some(want)
    });
    let line = format!(
        "{} {}",
        printable(request.method().as_str()),
        printable(request.uri().path())
    );
    let (mut response, note) = if !same {
        // All tunnels have one certificate and one address, so a browser may ask for another
        // tunnel on this connection. This status tells it to make a new one.
        let text = "This address is somewhere else.\n";
        (
            plain(StatusCode::MISDIRECTED_REQUEST, text),
            " (other host)".into(),
        )
    } else {
        pass(door, ip, request).await
    };
    let h = response.headers_mut();
    h.insert("x-robots-tag", HeaderValue::from_static("noindex"));
    // Without TLS there is nothing at this address; a browser should not even try.
    h.entry("strict-transport-security")
        .or_insert(HeaderValue::from_static("max-age=31536000"));
    if door.log {
        let status = response.status().as_u16();
        eprintln!("{line}  {status}  {} ms{note}", began.elapsed().as_millis());
    }
    response
}

async fn pass(door: &Door, ip: String, mut request: Request<Incoming>) -> (Response<Body>, String) {
    let Some(path) = request
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_owned())
        .filter(|p| p.starts_with('/'))
    else {
        return (
            plain(StatusCode::BAD_REQUEST, "Unusable request.\n"),
            String::new(),
        );
    };
    let ws = request
        .headers()
        .get("upgrade")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
        && request.version() == hyper::Version::HTTP_11;
    let visit = Visit {
        path,
        ip,
        headers: pairs(request.headers()),
        ws,
    };
    match headers::gate(&visit, door.key.as_ref().map(|k| k.as_str())) {
        Gate::Refuse => {
            let text = "This address needs its key. Ask for the whole link.\n";
            return (plain(StatusCode::FORBIDDEN, text), " (no key)".into());
        }
        Gate::Welcome { path, cookie } => {
            let mut r = plain(StatusCode::FOUND, "");
            for (k, v) in [("location", path), ("set-cookie", cookie)] {
                if let Ok(v) = HeaderValue::from_str(&v) {
                    r.headers_mut().insert(k, v);
                }
            }
            return (r, " (key)".into());
        }
        Gate::Pass => {}
    }
    let Ok(room) = door.room.clone().try_acquire_owned() else {
        let text = "Too many requests at once.\n";
        return (
            plain(StatusCode::SERVICE_UNAVAILABLE, text),
            " (too many)".into(),
        );
    };
    let app = match reach(door.port).await {
        Ok(app) => app,
        Err(e) => {
            let text = "The app behind this address does not answer.\n";
            return (
                plain(StatusCode::BAD_GATEWAY, text),
                format!(" (port {}: {e})", door.port),
            );
        }
    };
    let on_visitor = ws.then(|| hyper::upgrade::on(&mut request));
    let asked = async {
        let (mut sender, line) = hyper::client::conn::http1::handshake(TokioIo::new(app))
            .await
            .map_err(|e| e.to_string())?;
        tokio::spawn(line.with_upgrades());
        let request = for_app(door, &visit, request).ok_or("unusable request")?;
        sender
            .send_request(request)
            .await
            .map_err(|e| e.to_string())
    };
    match asked.await {
        Ok(r) => (for_visitor(door, r, on_visitor, room), String::new()),
        Err(e) => {
            let text = "The app behind this address did not answer properly.\n";
            (plain(StatusCode::BAD_GATEWAY, text), format!(" ({e})"))
        }
    }
}

/// Only this computer, whatever a request says.
async fn reach(port: u16) -> io::Result<TcpStream> {
    let app = match TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await {
        Ok(s) => s,
        // Some dev servers listen on ::1 only.
        Err(e) => TcpStream::connect((Ipv6Addr::LOCALHOST, port))
            .await
            .map_err(|_| e)?,
    };
    let _ = app.set_nodelay(true);
    Ok(app)
}

fn pairs(h: &HeaderMap) -> Vec<(String, String)> {
    h.iter()
        .map(|(k, v)| {
            let v = String::from_utf8_lossy(v.as_bytes()).into_owned();
            (k.as_str().to_owned(), v)
        })
        .collect()
}

fn map(list: Vec<(String, String)>) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (k, v) in list {
        if let (Ok(k), Ok(v)) = (
            k.parse::<HeaderName>(),
            HeaderValue::from_bytes(v.as_bytes()),
        ) {
            out.append(k, v);
        }
    }
    out
}

fn upgrade(h: &mut HeaderMap) {
    h.insert("connection", HeaderValue::from_static("upgrade"));
    h.insert("upgrade", HeaderValue::from_static("websocket"));
}

/// The path is taken as it is, never as another address.
fn for_app(door: &Door, visit: &Visit, request: Request<Incoming>) -> Option<Request<Incoming>> {
    let (from, body) = request.into_parts();
    let mut to = Request::new(body);
    *to.method_mut() = from.method;
    *to.uri_mut() = Uri::from(visit.path.parse::<hyper::http::uri::PathAndQuery>().ok()?);
    *to.headers_mut() = map(headers::to_app(visit, &door.site));
    if visit.ws {
        upgrade(to.headers_mut());
    }
    Some(to)
}

fn for_visitor(
    door: &Door,
    mut from: Response<Incoming>,
    on_visitor: Option<hyper::upgrade::OnUpgrade>,
    room: OwnedSemaphorePermit,
) -> Response<Body> {
    let status = from.status();
    let mut list = map(headers::to_visitor(&pairs(from.headers()), &door.site));
    if status == StatusCode::SWITCHING_PROTOCOLS {
        let Some(on_visitor) = on_visitor else {
            return plain(StatusCode::BAD_GATEWAY, "Unusable answer of the app.\n");
        };
        let on_app = hyper::upgrade::on(&mut from);
        tokio::spawn(async move {
            let _room = room;
            if let (Ok(a), Ok(b)) = tokio::join!(on_visitor, on_app) {
                let (mut a, mut b) = (TokioIo::new(a), TokioIo::new(b));
                let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
            }
        });
        upgrade(&mut list);
        let mut to = plain(status, "");
        *to.headers_mut() = list;
        return to;
    }
    // The place is free when the last byte is on its way or the visitor has left.
    let body = from.into_body().map_frame(move |f| {
        let _ = &room;
        f
    });
    let mut to = Response::new(body.boxed());
    *to.status_mut() = status;
    *to.headers_mut() = list;
    to
}

/// Nothing a visitor sends may move the cursor of the terminal.
fn printable(s: &str) -> String {
    let mut out: String = s.chars().filter(|c| !c.is_control()).take(120).collect();
    if s.chars().count() > 120 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_lines_stay_lines() {
        assert_eq!(printable("/a\x1b[2J\nb"), "/a[2Jb");
        assert_eq!(printable(&"x".repeat(200)).chars().count(), 121);
    }
}
