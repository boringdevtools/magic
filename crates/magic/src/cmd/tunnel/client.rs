//! The connection to the relay, and per visitor's request one to the app on this computer.

use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use futures_util::{SinkExt, StreamExt, stream};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Empty, StreamBody};
use hyper::body::{Bytes, Frame};
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue, Request};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::protocol::frame::CloseFrame;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use zeroize::Zeroizing;

use super::headers::{self, Gate, Site};
use super::proto::{self, CHUNK, Head, In, MAX_MESSAGE, Open, WINDOW};

const PING: Duration = Duration::from_secs(20);
/// Nothing heard for this long: the connection is dead.
const SILENT: Duration = Duration::from_secs(50);
const CONNECT: Duration = Duration::from_secs(15);
/// What a socket may have waiting for an app that does not read.
const SOCKET_BACKLOG: usize = 4 * MAX_MESSAGE;

/// Where the relay is.
#[derive(Debug, Clone)]
pub struct Relay {
    /// `relay-tunnel.example.com`.
    pub host: String,
    /// Plain HTTP on this computer instead, for tests.
    pub local: Option<SocketAddr>,
    pub token: Arc<Zeroizing<String>>,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub relay: Relay,
    pub name: String,
    /// Random per run: the same run may take its name back after a lost connection.
    pub run: String,
    pub port: u16,
    pub site: Site,
    pub key: Option<Arc<Zeroizing<String>>>,
    /// One line per request on stderr.
    pub log: bool,
}

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Why there is no connection.
#[derive(Debug)]
pub enum Refused {
    /// The relay said so; trying again does not help.
    Final(String),
    /// The network, or the relay for a moment.
    Later(String),
}

pub async fn connect(job: &Job) -> Result<Socket, Refused> {
    tokio::time::timeout(CONNECT, dial(job))
        .await
        .unwrap_or_else(|_| Err(Refused::Later("no answer from the relay".into())))
}

async fn dial(job: &Job) -> Result<Socket, Refused> {
    let later = |e: &dyn std::fmt::Display| Refused::Later(e.to_string());
    let relay = &job.relay;
    let scheme = if relay.local.is_some() { "ws" } else { "wss" };
    let url = format!(
        "{scheme}://{}/connect?name={}&run={}",
        relay.host, job.name, job.run
    );
    let mut request = url.into_client_request().map_err(|e| later(&e))?;
    let mut bearer = HeaderValue::from_str(&format!("Bearer {}", relay.token.as_str()))
        .map_err(|_| Refused::Final("the token has characters that no token has".into()))?;
    bearer.set_sensitive(true);
    request.headers_mut().insert("authorization", bearer);
    let tcp = match relay.local {
        Some(at) => TcpStream::connect(at).await,
        None => TcpStream::connect((relay.host.as_str(), 443)).await,
    }
    .map_err(|e| later(&format!("cannot reach {}: {e}", relay.host)))?;
    let _ = tcp.set_nodelay(true);
    match tokio_tungstenite::client_async_tls_with_config(request, tcp, Some(limits()), None).await
    {
        Ok((ws, _)) => Ok(ws),
        Err(WsError::Http(answer)) => Err(match answer.status().as_u16() {
            401 => Refused::Final(
                "the relay does not accept this token: run `magic tunnel setup` again".into(),
            ),
            409 => Refused::Final(format!(
                "the name {} is in use by another `magic tunnel`",
                job.name
            )),
            404 | 426 | 400 => Refused::Final(
                "the relay does not understand this version: run `magic tunnel setup` again".into(),
            ),
            n => Refused::Later(format!("the relay answered {n}")),
        }),
        Err(e) => Err(later(&e)),
    }
}

fn limits() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(2 * MAX_MESSAGE))
        .max_frame_size(Some(2 * MAX_MESSAGE))
}

type Out = mpsc::Sender<Message>;

/// What the reader knows about an open stream.
struct Stream {
    events: mpsc::UnboundedSender<In>,
    /// Bytes the visitor can still take.
    credit: Arc<Semaphore>,
    /// Bytes that the app has not taken yet.
    waiting: Arc<AtomicUsize>,
    task: tokio::task::AbortHandle,
}

type Streams = Arc<Mutex<HashMap<u32, Stream>>>;

fn locked(s: &Streams) -> std::sync::MutexGuard<'_, HashMap<u32, Stream>> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// Passes requests until the connection ends. Returns why it did.
pub async fn serve(job: Arc<Job>, ws: Socket) -> String {
    let (mut sink, mut source) = ws.split();
    let (out, mut queue) = mpsc::channel::<Message>(64);
    let mut writer = tokio::spawn(async move {
        while let Some(m) = queue.recv().await {
            if sink.send(m).await.is_err() {
                break;
            }
        }
    });
    let streams: Streams = Arc::default();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    let (mut heard, mut pinged) = (Instant::now(), Instant::now());
    let mut clock = SystemTime::now();
    let why = loop {
        tokio::select! {
            m = source.next() => {
                heard = Instant::now();
                match m {
                    Some(Ok(Message::Binary(b))) => {
                        if let Some((id, event)) = proto::decode(&b) {
                            on_frame(&job, &streams, &out, id, event);
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break "the relay closed the connection".into(),
                    Some(Ok(_)) => {}
                    Some(Err(e)) => break e.to_string(),
                }
            }
            _ = &mut writer => break "the connection was lost".into(),
            _ = tick.tick() => {
                // `Instant` stands still while the computer sleeps, this clock does not.
                let slept = clock.elapsed().unwrap_or_default() > Duration::from_secs(40);
                clock = SystemTime::now();
                if slept || heard.elapsed() > SILENT {
                    break "the connection was silent".into();
                }
                if pinged.elapsed() >= PING {
                    pinged = Instant::now();
                    // A full queue means that data flows; no ping needed.
                    let _ = out.try_send(Message::text("ping"));
                }
            }
        }
    };
    writer.abort();
    for (_, s) in locked(&streams).drain() {
        s.task.abort();
    }
    why
}

fn on_frame(job: &Arc<Job>, streams: &Streams, out: &Out, id: u32, event: In) {
    let mut all = locked(streams);
    let event = match event {
        In::Open(open) => {
            let (events, inbox) = mpsc::unbounded_channel();
            let credit = Arc::new(Semaphore::new(WINDOW));
            let waiting = Arc::new(AtomicUsize::new(0));
            let io = Io {
                id,
                out: out.clone(),
                credit: credit.clone(),
                waiting: waiting.clone(),
            };
            let (job, map) = (job.clone(), streams.clone());
            // The lock is held until the stream is in the map, so the task cannot leave before.
            let task = tokio::spawn(async move {
                request(&job, &io, *open, inbox).await;
                locked(&map).remove(&id);
            })
            .abort_handle();
            let stream = Stream {
                events,
                credit,
                waiting,
                task,
            };
            if let Some(old) = all.insert(id, stream) {
                old.task.abort();
            }
            return;
        }
        other => other,
    };
    let Some(s) = all.get(&id) else { return };
    let (size, limit) = match &event {
        In::Data(b) => (b.len(), WINDOW + CHUNK),
        In::Binary(b) => (b.len() + 1, SOCKET_BACKLOG),
        In::Text(t) => (t.len() + 1, SOCKET_BACKLOG),
        _ => (0, usize::MAX),
    };
    match event {
        In::Reset => {
            if let Some(s) = all.remove(&id) {
                s.task.abort();
            }
        }
        In::Credit(n) => {
            let n = n as usize;
            if s.credit.available_permits() + n <= 2 * WINDOW {
                s.credit.add_permits(n);
            }
        }
        event => {
            let close = matches!(event, In::Text(_) | In::Binary(_));
            if s.waiting.fetch_add(size, Ordering::Relaxed) + size > limit {
                // The app does not read: this stream ends, the others go on.
                s.task.abort();
                all.remove(&id);
                let bye = if close {
                    proto::close(id, 1013, "too slow")
                } else {
                    proto::reset(id)
                };
                let out = out.clone();
                tokio::spawn(async move { out.send(Message::binary(bye)).await });
            } else {
                let _ = s.events.send(event);
            }
        }
    }
}

/// The relay's side of one stream.
struct Io {
    id: u32,
    out: Out,
    credit: Arc<Semaphore>,
    waiting: Arc<AtomicUsize>,
}

impl Io {
    /// `Err` = the connection to the relay is gone.
    async fn send(&self, frame: Vec<u8>) -> Result<(), ()> {
        self.out.send(Message::binary(frame)).await.map_err(|_| ())
    }

    async fn data(&self, bytes: &[u8]) -> Result<(), ()> {
        for part in bytes.chunks(CHUNK) {
            let n = part.len() as u32;
            self.credit.acquire_many(n).await.map_err(|_| ())?.forget();
            self.send(proto::data(self.id, part)).await?;
        }
        Ok(())
    }

    async fn answer(&self, status: u16, extra: &[(&str, &str)], body: &str) -> Result<(), ()> {
        let mut headers: Vec<(String, String)> = [
            ("content-type", "text/plain; charset=utf-8"),
            ("cache-control", "no-store"),
        ]
        .iter()
        .chain(extra)
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect();
        headers.push(("content-length".into(), body.len().to_string()));
        self.send(proto::head(self.id, &Head { status, headers }))
            .await?;
        self.data(body.as_bytes()).await?;
        self.send(proto::end(self.id)).await
    }
}

async fn request(job: &Job, io: &Io, open: Open, inbox: mpsc::UnboundedReceiver<In>) {
    let began = Instant::now();
    let line = format!(
        "{} {}",
        printable(&open.method),
        printable(path_only(&open.path))
    );
    let (status, note) = match headers::gate(&open, job.key.as_ref().map(|k| k.as_str())) {
        Gate::Refuse => {
            let text = "This address needs its key. Ask for the whole link.\n";
            let _ = io.answer(403, &[], text).await;
            (403, " (no key)".into())
        }
        Gate::Welcome { path, cookie } => {
            let more = [("location", path.as_str()), ("set-cookie", cookie.as_str())];
            let _ = io.answer(302, &more, "").await;
            (302, " (key)".into())
        }
        Gate::Pass => match reach(job.port).await {
            Err(e) => {
                let text = "The app behind this address does not answer.\n";
                let _ = io.answer(502, &[], text).await;
                (502, format!(" (port {}: {e})", job.port))
            }
            Ok(app) if open.ws => socket(job, io, &open, inbox, app).await,
            Ok(app) => exchange(job, io, &open, inbox, app).await,
        },
    };
    if job.log {
        eprintln!("{line}  {status}  {} ms{note}", began.elapsed().as_millis());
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

/// A request for the app; the path is taken as it is, never as another address.
fn build<B>(job: &Job, open: &Open, body: B) -> Option<Request<B>> {
    if !open.path.starts_with('/') {
        return None;
    }
    let mut request = Request::new(body);
    *request.method_mut() = open.method.parse().ok()?;
    *request.uri_mut() =
        tokio_tungstenite::tungstenite::http::uri::PathAndQuery::try_from(open.path.as_str())
            .ok()?
            .into();
    for (k, v) in headers::to_app(open, &job.site) {
        if let (Ok(k), Ok(v)) = (
            k.parse::<HeaderName>(),
            HeaderValue::from_bytes(v.as_bytes()),
        ) {
            request.headers_mut().append(k, v);
        }
    }
    Some(request)
}

fn head_of(job: &Job, status: u16, headers: &hyper::HeaderMap) -> Head {
    let list: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_owned(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    Head {
        status,
        headers: headers::to_visitor(&list, &job.site),
    }
}

async fn exchange(
    job: &Job,
    io: &Io,
    open: &Open,
    inbox: mpsc::UnboundedReceiver<In>,
    app: TcpStream,
) -> (u16, String) {
    let body: BoxBody<Bytes, io::Error> = if open.body {
        let (id, out, waiting) = (io.id, io.out.clone(), io.waiting.clone());
        let parts = stream::unfold(
            (inbox, out, waiting),
            move |(mut inbox, out, waiting)| async move {
                match inbox.recv().await? {
                    In::Data(b) => {
                        waiting.fetch_sub(b.len(), Ordering::Relaxed);
                        let _ = out.send(Message::binary(proto::credit(id, b.len()))).await;
                        Some((Ok(Frame::data(Bytes::from(b))), (inbox, out, waiting)))
                    }
                    _ => None,
                }
            },
        );
        // hyper wants `Sync`; the stream is only ever polled by one task.
        BodyExt::boxed(StreamBody::new(sync(parts)))
    } else {
        Empty::new().map_err(|e| match e {}).boxed()
    };
    let bad = |e: String| async move {
        let text = "The app behind this address did not answer properly.\n";
        let _ = io.answer(502, &[], text).await;
        (502, format!(" ({e})"))
    };
    let Some(request) = build(job, open, body) else {
        return bad("unusable request".into()).await;
    };
    let (mut sender, conn) = match hyper::client::conn::http1::handshake(hyper_io::Io(app)).await {
        Ok(x) => x,
        Err(e) => return bad(e.to_string()).await,
    };
    // Ends with this request: the guard aborts it when the visitor leaves.
    let _conn = Abort(tokio::spawn(async move {
        let _ = conn.await;
    }));
    let response = match sender.send_request(request).await {
        Ok(r) => r,
        Err(e) => return bad(e.to_string()).await,
    };
    let status = response.status().as_u16();
    let head = head_of(job, status, response.headers());
    if io.send(proto::head(io.id, &head)).await.is_err() {
        return (status, " (connection lost)".into());
    }
    let mut body = response.into_body();
    while let Some(part) = body.frame().await {
        let sent = match part {
            Ok(part) => match part.data_ref() {
                Some(bytes) => io.data(bytes).await,
                None => Ok(()),
            },
            Err(e) => {
                let _ = io.send(proto::reset(io.id)).await;
                return (status, format!(" (broke off: {e})"));
            }
        };
        if sent.is_err() {
            return (status, " (connection lost)".into());
        }
    }
    let _ = io.send(proto::end(io.id)).await;
    (status, String::new())
}

struct Abort(tokio::task::JoinHandle<()>);

impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn socket(
    job: &Job,
    io: &Io,
    open: &Open,
    mut inbox: mpsc::UnboundedReceiver<In>,
    app: TcpStream,
) -> (u16, String) {
    let fail = |e: String| async move {
        let _ = io
            .answer(
                502,
                &[],
                "The app behind this address did not answer properly.\n",
            )
            .await;
        (502, format!(" ({e})"))
    };
    let Some(mut request) = build(job, open, ()) else {
        return fail("unusable request".into()).await;
    };
    // This side makes its own handshake, without compression.
    let host = request.headers().get("host").cloned();
    let mut uri = String::from("ws://localhost");
    uri.push_str(&open.path);
    let Ok(own) = uri.as_str().into_client_request() else {
        return fail("unusable request".into()).await;
    };
    for name in ["sec-websocket-extensions", "sec-websocket-accept"] {
        request.headers_mut().remove(name);
    }
    for (k, v) in own.headers() {
        request.headers_mut().insert(k, v.clone());
    }
    *request.uri_mut() = own.uri().clone();
    if let Some(host) = host {
        request.headers_mut().insert("host", host);
    }
    let (ws, answer) =
        match tokio_tungstenite::client_async_with_config(request, app, Some(limits())).await {
            Ok(x) => x,
            Err(WsError::Http(r)) => {
                let status = r.status().as_u16();
                let mut head = head_of(job, status, r.headers());
                head.headers.retain(|(k, _)| k != "content-length");
                let _ = io.send(proto::head(io.id, &head)).await;
                let _ = io.data(r.body().as_deref().unwrap_or_default()).await;
                let _ = io.send(proto::end(io.id)).await;
                return (status, " (WebSocket refused)".into());
            }
            Err(e) => return fail(e.to_string()).await,
        };
    let mut head = head_of(job, 101, answer.headers());
    head.headers.retain(|(k, _)| {
        !matches!(
            k.as_str(),
            "sec-websocket-accept" | "sec-websocket-extensions" | "content-length"
        )
    });
    if io.send(proto::head(io.id, &head)).await.is_err() {
        return (101, String::new());
    }
    let (mut to_app, mut from_app) = ws.split();
    let id = io.id;
    // Two directions on their own, or a slow app and a slow visitor could block each other.
    let up = async {
        while let Some(event) = inbox.recv().await {
            let (message, size) = match event {
                In::Text(t) => {
                    let n = t.len() + 1;
                    (Message::text(t), n)
                }
                In::Binary(b) => {
                    let n = b.len() + 1;
                    (Message::binary(b), n)
                }
                In::Close(c) => {
                    let frame = CloseFrame {
                        code: c.code.into(),
                        reason: c.reason.into(),
                    };
                    let sayable = frame.code.is_allowed();
                    let _ = to_app.send(Message::Close(sayable.then_some(frame))).await;
                    return;
                }
                _ => continue,
            };
            if to_app.send(message).await.is_err() {
                return std::future::pending().await;
            }
            io.waiting.fetch_sub(size, Ordering::Relaxed);
        }
    };
    let down = async {
        loop {
            let (frame, last) = match from_app.next().await {
                Some(Ok(Message::Text(t))) if t.len() <= MAX_MESSAGE => {
                    (proto::text(id, &t), false)
                }
                Some(Ok(Message::Binary(b))) if b.len() <= MAX_MESSAGE => {
                    (proto::binary(id, &b), false)
                }
                Some(Ok(Message::Text(_) | Message::Binary(_))) => {
                    (proto::close(id, 1009, "message too big"), true)
                }
                Some(Ok(Message::Close(c))) => {
                    let (code, reason) = c.map_or((1005, String::new()), |c| {
                        (c.code.into(), c.reason.to_string())
                    });
                    (proto::close(id, code, &reason), true)
                }
                Some(Ok(_)) => continue,
                Some(Err(_)) | None => (proto::close(id, 1011, ""), true),
            };
            if io.send(frame).await.is_err() || last {
                return;
            }
        }
    };
    tokio::select! {
        () = up => {}
        () = down => {}
    }
    (101, " (WebSocket closed)".into())
}

fn path_only(path: &str) -> &str {
    path.split(['?', '#']).next().unwrap_or("")
}

/// Nothing a visitor sends may move the cursor of the terminal.
fn printable(s: &str) -> String {
    let mut out: String = s.chars().filter(|c| !c.is_control()).take(120).collect();
    if s.chars().count() > 120 {
        out.push('…');
    }
    out
}

/// Makes a `Send` stream `Sync`: it can only be used through `&mut`.
fn sync<S>(s: S) -> SyncStream<S>
where
    S: stream::Stream + Send + 'static,
{
    SyncStream(Mutex::new(Box::pin(s)))
}

struct SyncStream<S>(Mutex<std::pin::Pin<Box<S>>>);

impl<S: stream::Stream> stream::Stream for SyncStream<S> {
    type Item = S::Item;
    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<S::Item>> {
        let inner = self.get_mut().0.get_mut();
        inner
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
            .poll_next(cx)
    }
}

/// tokio's sockets for hyper (what `hyper-util` has, without the rest of it).
mod hyper_io {
    use std::pin::Pin;
    use std::task::{Context, Poll, ready};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    pub struct Io(pub tokio::net::TcpStream);

    impl hyper::rt::Read for Io {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            mut buf: hyper::rt::ReadBufCursor<'_>,
        ) -> Poll<std::io::Result<()>> {
            let mut space = [0u8; 16 * 1024];
            let want = space.len().min(buf.remaining());
            let mut read = ReadBuf::new(&mut space[..want]);
            ready!(Pin::new(&mut self.get_mut().0).poll_read(cx, &mut read))?;
            buf.put_slice(read.filled());
            Poll::Ready(Ok(()))
        }
    }

    impl hyper::rt::Write for Io {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Pin::new(&mut self.get_mut().0).poll_write(cx, buf)
        }
        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.get_mut().0).poll_flush(cx)
        }
        fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.get_mut().0).poll_shutdown(cx)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_lines_stay_lines() {
        assert_eq!(printable("/a\x1b[2J\nb"), "/a[2Jb");
        assert_eq!(printable(&"x".repeat(200)).chars().count(), 121);
        assert_eq!(path_only("/a?key=1"), "/a");
    }
}
