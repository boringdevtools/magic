//! HTTPS receiver: serve loop, limits, answers (D7..D13).

use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use rustls::{ServerConnection, StreamOwned};
use sha2::{Digest, Sha256};

use super::http::{self, Body, BodyKind, Head, HttpError};
use super::multipart::{self, Sink};
use super::store::{self, Batch};
use super::throttle::{self, Throttle};
use crate::cmd::common;

/// Most raw bytes dropped before the close, after a right key.
const DRAIN_MAX: usize = 256 * 1024;
const ACCEPT_FAILS_MAX: u32 = 50;
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// Notifications shown at the same time; more are skipped.
const NOTES_MAX: usize = 4;

/// `eprintln!` panics when stderr is a closed pipe; this does not.
macro_rules! log {
    ($($arg:tt)*) => {{
        let _ = writeln!(io::stderr(), $($arg)*);
    }};
}

/// Everything the receiver needs; `run` builds it from config and state.
#[derive(Debug, Clone)]
pub struct Ctx {
    /// Existing target dir, absolute.
    pub dir: PathBuf,
    /// Per request.
    pub max_bytes: u64,
    /// `Paths::auth()`; read for every request (D6).
    pub auth_file: PathBuf,
    /// Served as `/ca.crt`.
    pub ca_der: Vec<u8>,
    /// Desktop notification after an upload.
    pub notify: bool,
}

#[derive(Debug, Clone, Copy)]
struct Limits {
    conns: usize,
    /// Connections of one address, so one host cannot take them all.
    per_ip: usize,
    uploads: usize,
    /// Handshake and request head together; also for writing the answer.
    head: Duration,
    idle: Duration,
    /// Time for the client to read an early answer.
    linger: Duration,
    keep_free: u64,
    max_files: usize,
    /// Free space is checked again after this many bytes.
    space_step: u64,
    free: fn(&Path) -> io::Result<u64>,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            conns: 32,
            per_ip: 8,
            uploads: 4,
            head: Duration::from_secs(10),
            idle: Duration::from_secs(30),
            linger: Duration::from_millis(500),
            keep_free: 256 << 20,
            max_files: 100,
            space_step: 16 << 20,
            free: store::free_bytes,
        }
    }
}

struct Shared {
    tls: Arc<rustls::ServerConfig>,
    ctx: Ctx,
    limits: Limits,
    throttle: Mutex<Throttle>,
    conns: Arc<AtomicUsize>,
    peers: Peers,
    uploads: Arc<AtomicUsize>,
    notes: Arc<AtomicUsize>,
}

impl Shared {
    fn new(tls: Arc<rustls::ServerConfig>, ctx: Ctx, limits: Limits) -> Shared {
        Shared {
            tls,
            ctx,
            limits,
            throttle: Mutex::default(),
            conns: Arc::default(),
            peers: Peers::default(),
            uploads: Arc::default(),
            notes: Arc::default(),
        }
    }

    fn throttle(&self) -> MutexGuard<'_, Throttle> {
        self.throttle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One of a limited number; freed on drop, also in a panic.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(used: &Arc<AtomicUsize>, max: usize) -> Option<Slot> {
        // Not `fetch_update`: newer Rust deprecates it, older Rust lacks `try_update`.
        let mut n = used.load(Ordering::SeqCst);
        while n < max {
            match used.compare_exchange(n, n + 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return Some(Slot(used.clone())),
                Err(now) => n = now,
            }
        }
        None
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Open connections per address.
type Peers = Arc<Mutex<HashMap<IpAddr, usize>>>;

/// One connection of an address; freed on drop, also in a panic.
struct PeerSlot(Peers, IpAddr);

impl PeerSlot {
    fn take(peers: &Peers, ip: IpAddr, max: usize) -> Option<PeerSlot> {
        let mut map = peers.lock().unwrap_or_else(PoisonError::into_inner);
        let used = map.get(&ip).copied().unwrap_or(0);
        if used >= max {
            return None;
        }
        map.insert(ip, used + 1);
        Some(PeerSlot(peers.clone(), ip))
    }
}

impl Drop for PeerSlot {
    fn drop(&mut self) {
        let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match map.get_mut(&self.1) {
            Some(used) if *used > 1 => *used -= 1,
            _ => {
                map.remove(&self.1);
            }
        }
    }
}

/// A socket with an idle timeout and an optional end time.
struct Timed {
    tcp: TcpStream,
    deadline: Option<Instant>,
    idle: Duration,
}

impl Timed {
    /// The timeout for the next read or write; never zero.
    fn budget(&self) -> io::Result<Duration> {
        let mut time = self.idle;
        if let Some(deadline) = self.deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            time = time.min(left);
        }
        Ok(time.max(Duration::from_millis(1)))
    }
}

/// macOS refuses a timeout on a socket the peer has shut down; it cannot block.
fn set_timeout(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.kind() != io::ErrorKind::InvalidInput => Err(e),
        _ => Ok(()),
    }
}

/// A socket timeout shows as `WouldBlock`; `rustls` must not retry it.
fn timed_out(e: io::Error) -> io::Error {
    match e.kind() {
        io::ErrorKind::WouldBlock => io::ErrorKind::TimedOut.into(),
        _ => e,
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        set_timeout(self.tcp.set_read_timeout(Some(self.budget()?)))?;
        self.tcp.read(buf).map_err(timed_out)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        set_timeout(self.tcp.set_write_timeout(Some(self.budget()?)))?;
        self.tcp.write(buf).map_err(timed_out)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

type Tls = StreamOwned<ServerConnection, Timed>;

/// Accept connections until the listener fails.
pub fn serve(listener: TcpListener, tls: Arc<rustls::ServerConfig>, ctx: Ctx) -> Result<()> {
    store::sweep(&ctx.dir);
    serve_with(listener, tls, ctx, Limits::default())
}

fn serve_with(
    listener: TcpListener,
    tls: Arc<rustls::ServerConfig>,
    ctx: Ctx,
    limits: Limits,
) -> Result<()> {
    let shared = Arc::new(Shared::new(tls, ctx, limits));
    accept_loop(
        || listener.accept(),
        |tcp, peer| admit(&shared, tcp, peer),
        ACCEPT_PAUSE,
    )
}

/// Errors like EMFILE pass; only many in a row end the loop.
fn accept_loop(
    mut accept: impl FnMut() -> io::Result<(TcpStream, SocketAddr)>,
    mut handle: impl FnMut(TcpStream, SocketAddr),
    pause: Duration,
) -> Result<()> {
    let mut fails = 0;
    loop {
        match accept() {
            Ok((tcp, peer)) => {
                fails = 0;
                handle(tcp, peer);
            }
            Err(e) => {
                fails += 1;
                if fails >= ACCEPT_FAILS_MAX {
                    return Err(e).context("cannot accept connections");
                }
                thread::sleep(pause);
            }
        }
    }
}

/// Peer and connection limit, then a thread. A refused peer gets no byte.
fn admit(shared: &Arc<Shared>, tcp: TcpStream, peer: SocketAddr) {
    if !throttle::peer_ok(peer.ip()) {
        return;
    }
    let Some(slot) = Slot::take(&shared.conns, shared.limits.conns) else {
        return;
    };
    let ip = throttle::norm(peer.ip());
    let Some(peer_slot) = PeerSlot::take(&shared.peers, ip, shared.limits.per_ip) else {
        return;
    };
    let shared = shared.clone();
    // On failure the closure is dropped, with the socket and the slot.
    let spawned = thread::Builder::new().spawn(move || {
        let saved = connection(&shared, tcp, ip);
        drop((slot, peer_slot));
        if !shared.ctx.notify || saved.is_empty() {
            return;
        }
        // A hung notification daemon must not pile up threads.
        if let Some(_note) = Slot::take(&shared.notes, NOTES_MAX) {
            common::notify("drop", &notify_text(&saved));
        }
    });
    if let Err(e) = spawned {
        log!("drop: cannot start a thread: {e}");
    }
}

fn notify_text(names: &[String]) -> String {
    let n = names.len();
    let s = if n == 1 { "" } else { "s" };
    let mut list = names[..n.min(3)].join(", ");
    if n > 3 {
        list.push_str(&format!(", +{}", n - 3));
    }
    let list = list
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("{n} file{s} from iPhone\n{list}")
}

struct Refusal {
    status: u16,
    msg: &'static str,
    /// `Retry-After`, seconds.
    retry: Option<u64>,
}

fn refusal(status: u16, msg: &'static str) -> Refusal {
    Refusal {
        status,
        msg,
        retry: None,
    }
}

impl From<HttpError> for Refusal {
    fn from(e: HttpError) -> Self {
        refusal(e.status, e.msg)
    }
}

enum Answer {
    Cert,
    Saved { names: Vec<String>, bytes: u64 },
    Refused(Refusal),
}

/// What to do with request bytes that were not read.
enum Rest {
    Nothing,
    /// Before the key: read nothing more, only wait.
    Wait,
    /// After a right key: drop some raw bytes.
    Drain,
}

/// Serves one request; returns the saved names.
fn connection(shared: &Shared, tcp: TcpStream, ip: IpAddr) -> Vec<String> {
    let limits = shared.limits;
    let Ok(conn) = ServerConnection::new(shared.tls.clone()) else {
        return Vec::new();
    };
    let sock = Timed {
        tcp,
        deadline: Some(Instant::now() + limits.head),
        idle: limits.idle,
    };
    let mut reader = BufReader::new(StreamOwned::new(conn, sock));
    // `None`: a failed handshake or a cut connection; no answer, no log.
    let Some((answer, rest)) = request(shared, &mut reader, ip) else {
        return Vec::new();
    };

    let (status, content_type, extra, body, saved) = match answer {
        Answer::Cert => {
            let der = shared.ctx.ca_der.clone();
            (200, "application/x-x509-ca-cert", vec![], der, Vec::new())
        }
        Answer::Saved { names, bytes } => {
            log!(
                "drop: {ip} saved {} file(s), {bytes} bytes: {names:?}",
                names.len()
            );
            let body = serde_json::json!({ "saved": names }).to_string();
            (200, "application/json", vec![], body.into_bytes(), names)
        }
        Answer::Refused(r) => {
            log!("drop: {ip} refused: {} {}", r.status, r.msg);
            let extra = r.retry.map(|s| ("Retry-After", s.to_string()));
            let body = serde_json::json!({ "error": r.msg }).to_string();
            let extra = extra.into_iter().collect();
            (
                r.status,
                "application/json",
                extra,
                body.into_bytes(),
                Vec::new(),
            )
        }
    };

    let tls = reader.get_mut();
    tls.sock.deadline = Some(Instant::now() + limits.head);
    if http::write_answer(tls, status, content_type, &extra, &body).is_ok() {
        tls.conn.send_close_notify();
        let _ = tls.flush();
        let _ = tls.sock.tcp.shutdown(Shutdown::Write);
        match rest {
            Rest::Nothing => {}
            Rest::Wait => thread::sleep(limits.linger),
            Rest::Drain => drain(&mut tls.sock, limits.linger),
        }
    }
    saved
}

/// Closing with unread bytes resets the connection and can lose the answer.
fn drain(sock: &mut Timed, linger: Duration) {
    let end = Instant::now() + linger;
    sock.deadline = Some(end);
    let mut buf = [0; 8 * 1024];
    let mut room = DRAIN_MAX;
    while room > 0 {
        match sock.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => room = room.saturating_sub(n),
        }
    }
    thread::sleep(end.saturating_duration_since(Instant::now()));
}

/// Head, route, key, upload; in this order (D8).
fn request(shared: &Shared, reader: &mut BufReader<Tls>, ip: IpAddr) -> Option<(Answer, Rest)> {
    let head = match http::read_head(reader) {
        Ok(head) => head,
        Err(http::Error::Http(e)) => return Some((Answer::Refused(e.into()), Rest::Wait)),
        Err(http::Error::Io(_)) => return None,
    };
    let unread = || match head.body {
        BodyKind::None | BodyKind::Length(0) => Rest::Nothing,
        _ => Rest::Wait,
    };
    match (head.method.as_str(), head.path.as_str()) {
        ("GET", "/ca.crt") => return Some((Answer::Cert, unread())),
        ("POST", "/drop") => {}
        _ => return Some((Answer::Refused(refusal(404, "not found")), unread())),
    }
    if let Err(r) = check_key(shared, ip, head.key.as_deref()) {
        return Some((Answer::Refused(r), unread()));
    }
    let Some(_slot) = Slot::take(&shared.uploads, shared.limits.uploads) else {
        let busy = Refusal {
            retry: Some(5),
            ..refusal(503, "too many uploads, try again")
        };
        return Some((Answer::Refused(busy), Rest::Drain));
    };
    reader.get_mut().sock.deadline = None;
    match receive(shared, reader, &head) {
        Ok((names, bytes)) => Some((Answer::Saved { names, bytes }, Rest::Nothing)),
        Err(Some(r)) => Some((Answer::Refused(r), Rest::Drain)),
        Err(None) => {
            log!("drop: {ip} upload cut, nothing saved");
            None
        }
    }
}

fn throttled(wait: Duration) -> Refusal {
    let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
    Refusal {
        retry: Some(secs.max(1)),
        ..refusal(429, "too many wrong keys")
    }
}

fn check_key(shared: &Shared, ip: IpAddr, key: Option<&str>) -> Result<(), Refusal> {
    let blocked = shared.throttle().blocked(ip, Instant::now());
    if let Some(wait) = blocked {
        return Err(throttled(wait));
    }
    // Read each time, so a new key works without a restart (D6).
    let text = std::fs::read_to_string(&shared.ctx.auth_file).unwrap_or_default();
    let want = text.trim();
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    if want.len() != 64 || !want.bytes().all(hex) {
        log!("drop: auth file is missing or bad, run `magic drop key`");
        return Err(refusal(500, "server is not set up"));
    }

    let got = key.map(|k| format!("{:x}", Sha256::digest(k.as_bytes())));
    // One lock for check and record, so parallel guesses cannot slip through.
    let mut throttle = shared.throttle();
    let now = Instant::now();
    if let Some(wait) = throttle.blocked(ip, now) {
        return Err(throttled(wait));
    }
    if got.is_some_and(|got| same(got.as_bytes(), want.as_bytes())) {
        throttle.ok(ip);
        return Ok(());
    }
    match throttle.fail(ip, now) {
        Some(wait) => Err(throttled(wait)),
        None => Err(refusal(401, "wrong or missing key")),
    }
}

/// Compares all bytes, in the same time for any difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    let diff = a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y));
    a.len() == b.len() && std::hint::black_box(diff) == 0
}

/// Refuses if the disk would have less than `keep_free` after `more` bytes.
fn check_space(shared: &Shared, more: u64) -> io::Result<()> {
    let free = (shared.limits.free)(&shared.ctx.dir)?;
    if more.saturating_add(shared.limits.keep_free) > free {
        return Err(io::ErrorKind::StorageFull.into());
    }
    Ok(())
}

fn disk_error(e: &io::Error) -> Refusal {
    use io::ErrorKind::{QuotaExceeded, StorageFull};
    match e.kind() {
        StorageFull | QuotaExceeded => refusal(507, "not enough disk space"),
        _ => {
            log!("drop: cannot save: {e}");
            refusal(500, "cannot save the file")
        }
    }
}

struct Upload<'a> {
    shared: &'a Shared,
    batch: Batch,
    file: Option<std::fs::File>,
    bytes: u64,
    /// Bytes since the last space check.
    unchecked: u64,
}

impl Sink for Upload<'_> {
    fn start(&mut self, name: &str) -> io::Result<()> {
        check_space(self.shared, 0)?;
        self.unchecked = 0;
        self.file = Some(self.batch.file(name)?.try_clone()?);
        Ok(())
    }

    fn data(&mut self, data: &[u8]) -> io::Result<()> {
        let len = data.len() as u64;
        self.bytes += len;
        self.unchecked += len;
        if self.unchecked >= self.shared.limits.space_step {
            check_space(self.shared, 0)?;
            self.unchecked = 0;
        }
        match &mut self.file {
            Some(file) => file.write_all(data),
            None => Err(io::Error::other("no open file")),
        }
    }

    fn end(&mut self) -> io::Result<()> {
        self.file = None;
        Ok(())
    }
}

/// Streams the body to disk. `Err(None)`: the connection is gone.
fn receive(
    shared: &Shared,
    reader: &mut BufReader<Tls>,
    head: &Head,
) -> Result<(Vec<String>, u64), Option<Refusal>> {
    let length = match head.body {
        BodyKind::None => return Err(Some(refusal(411, "length required"))),
        BodyKind::Length(n) => n,
        BodyKind::Chunked => 0,
    };
    let boundary = head.content_type.as_deref().and_then(multipart::boundary);
    let boundary = boundary.ok_or_else(|| refusal(400, "expected multipart/form-data"))?;
    if length > shared.ctx.max_bytes {
        return Err(Some(refusal(413, "body too large")));
    }
    check_space(shared, length).map_err(|e| disk_error(&e))?;
    if head.expect_continue {
        let tls = reader.get_mut();
        tls.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .and_then(|()| tls.flush())
            .map_err(|_| None)?;
    }
    let body = match Body::new(reader, head.body, shared.ctx.max_bytes) {
        Ok(body) => body,
        Err(http::Error::Http(e)) => return Err(Some(e.into())),
        Err(http::Error::Io(_)) => return Err(None),
    };

    let mut upload = Upload {
        shared,
        batch: Batch::new(&shared.ctx.dir),
        file: None,
        bytes: 0,
        unchecked: 0,
    };
    // Any early return drops the batch, which removes its parts.
    let files = multipart::parse(body, &boundary, shared.limits.max_files, &mut upload).map_err(
        |e| match e {
            multipart::Error::Bad(msg) => Some(refusal(400, msg)),
            multipart::Error::TooMany => Some(refusal(413, "too many files")),
            multipart::Error::Sink(e) => Some(disk_error(&e)),
            multipart::Error::Read(e) if http::too_large(&e) => {
                Some(refusal(413, "body too large"))
            }
            multipart::Error::Read(e) => match e.kind() {
                io::ErrorKind::TimedOut => Some(refusal(408, "upload timed out")),
                io::ErrorKind::InvalidData => Some(refusal(400, "bad request body")),
                _ => None,
            },
        },
    )?;
    if files == 0 {
        return Err(Some(refusal(400, "no file in the request")));
    }
    let bytes = upload.bytes;
    let names = upload.batch.publish().map_err(|e| disk_error(&e))?;
    Ok((names, bytes))
}

#[cfg(test)]
mod tests;
