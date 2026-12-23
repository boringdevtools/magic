use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::pki_types::{PrivateKeyDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig, StreamOwned};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use super::*;

const KEY: &str = "abcdefghijklmnopqrstuvwxyz";
const CAP: Duration = Duration::from_secs(10);

type Client = StreamOwned<ClientConnection, TcpStream>;

struct Server {
    addr: SocketAddr,
    root: TempDir,
    client: Arc<ClientConfig>,
}

fn limits() -> Limits {
    Limits {
        conns: 16,
        per_ip: 16,
        uploads: 4,
        head: Duration::from_secs(5),
        idle: Duration::from_secs(5),
        linger: Duration::from_millis(300),
        keep_free: 0,
        max_files: 5,
        space_step: 1024,
        free: |_| Ok(u64::MAX),
    }
}

fn tls_pair() -> (Arc<ServerConfig>, Arc<ClientConfig>) {
    let ca_key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(params, ca_key);
    let leaf_key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec!["localhost".to_string()])
        .unwrap()
        .signed_by(&leaf_key, &issuer)
        .unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server = ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf.der().clone()],
            PrivateKeyDer::Pkcs8(leaf_key.serialize_der().into()),
        )
        .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(ca.der().clone()).unwrap();
    let client = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    (Arc::new(server), Arc::new(client))
}

fn hash(key: &str) -> String {
    format!("{:x}\n", Sha256::digest(key.as_bytes()))
}

fn start(edit: impl FnOnce(&mut Limits, &mut Ctx)) -> Server {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("in");
    std::fs::create_dir(&dir).unwrap();
    let auth_file = root.path().join("auth");
    std::fs::write(&auth_file, hash(KEY)).unwrap();
    let mut ctx = Ctx {
        dir,
        max_bytes: 8 << 20,
        auth_file,
        ca_der: vec![0x30, 0x82, 0, 1, 2, 255],
        notify: false,
    };
    let mut limits = limits();
    edit(&mut limits, &mut ctx);
    let (server, client) = tls_pair();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || serve_with(listener, server, ctx, limits));
    Server { addr, root, client }
}

impl Server {
    fn tcp(&self) -> TcpStream {
        let tcp = TcpStream::connect(self.addr).unwrap();
        tcp.set_read_timeout(Some(CAP)).unwrap();
        tcp.set_write_timeout(Some(CAP)).unwrap();
        tcp
    }

    fn connect(&self) -> Client {
        let name = ServerName::try_from("localhost").unwrap();
        let conn = ClientConnection::new(self.client.clone(), name).unwrap();
        StreamOwned::new(conn, self.tcp())
    }

    /// Sends a whole request and reads the whole answer.
    fn send(&self, request: &[u8]) -> Answer {
        let mut c = self.connect();
        c.write_all(request).unwrap();
        c.flush().unwrap();
        answer(&mut c)
    }

    /// Names in the target dir, sorted.
    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.root.path().join("in"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn read(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.root.path().join("in").join(name)).unwrap()
    }

    fn set_auth(&self, text: &str) {
        std::fs::write(self.root.path().join("auth"), text).unwrap();
    }
}

struct Answer {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Answer {
    fn text(&self) -> &str {
        std::str::from_utf8(&self.body).unwrap()
    }
}

fn parse_answer(raw: &[u8]) -> Answer {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n");
    let end = end.unwrap_or_else(|| panic!("no answer: {:?}", String::from_utf8_lossy(raw)));
    let head = String::from_utf8(raw[..end].to_vec()).unwrap();
    Answer {
        status: head[9..12].parse().unwrap(),
        head,
        body: raw[end + 4..].to_vec(),
    }
}

fn answer(c: &mut Client) -> Answer {
    let mut raw = Vec::new();
    // A reset after the answer is fine.
    let _ = c.read_to_end(&mut raw);
    parse_answer(&raw)
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < CAP, "timed out: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn multipart(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, data) in files {
        body.extend_from_slice(
            format!("--XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n")
                .as_bytes(),
        );
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(b"--XyZ--\r\n");
    body
}

/// A request head for `POST /drop`; `extra` are whole header lines.
fn head(key: &str, extra: &str) -> Vec<u8> {
    format!(
        "POST /drop HTTP/1.1\r\nHost: x\r\nX-Drop-Key: {key}\r\n\
         Content-Type: multipart/form-data; boundary=XyZ\r\n{extra}\r\n"
    )
    .into_bytes()
}

fn upload(key: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let body = multipart(files);
    let mut request = head(key, &format!("Content-Length: {}\r\n", body.len()));
    request.extend_from_slice(&body);
    request
}

fn chunked(key: &str, body: &[u8], step: usize) -> Vec<u8> {
    let mut request = head(key, "Transfer-Encoding: chunked\r\n");
    for chunk in body.chunks(step) {
        request.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
        request.extend_from_slice(chunk);
        request.extend_from_slice(b"\r\n");
    }
    request.extend_from_slice(b"0\r\n\r\n");
    request
}

#[test]
fn upload_saves_and_answers_json() {
    let s = start(|_, _| {});
    let a = s.send(&upload(KEY, &[("a.txt", b"hello"), ("b.txt", b"")]));
    assert_eq!(a.status, 200);
    assert!(
        a.head.contains("Content-Type: application/json"),
        "{}",
        a.head
    );
    assert_eq!(a.text(), r#"{"saved":["a.txt","b.txt"]}"#);
    assert_eq!(s.files(), ["a.txt", "b.txt"]);
    assert_eq!(s.read("a.txt"), b"hello");
}

#[test]
fn chunked_upload() {
    let s = start(|_, _| {});
    let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    let a = s.send(&chunked(KEY, &multipart(&[("c.bin", &data)]), 777));
    assert_eq!(a.status, 200, "{}", a.text());
    assert_eq!(s.read("c.bin"), data);
}

/// Focus 1: cut at 90 % leaves nothing behind.
#[test]
fn cut_upload_leaves_nothing() {
    let s = start(|_, _| {});
    let data = vec![7u8; 2 << 20];
    let body = multipart(&[("first.txt", b"x"), ("video.mov", &data)]);
    let by_length = {
        let mut r = head(KEY, &format!("Content-Length: {}\r\n", body.len()));
        r.extend_from_slice(&body);
        r
    };
    for request in [by_length, chunked(KEY, &body, 4096)] {
        let mut c = s.connect();
        c.write_all(&request[..request.len() * 9 / 10]).unwrap();
        c.flush().unwrap();
        wait_for("a part", || s.files().len() == 2);
        assert!(s.files().iter().all(|n| n.ends_with(".part")));
        drop(c);
        wait_for("cleanup", || s.files().is_empty());
    }
}

/// Focus 2: equal names are all kept.
#[test]
fn same_names_are_all_kept() {
    let s = start(|_, _| {});
    let a = s.send(&upload(
        KEY,
        &[("IMG_0001.HEIC", b"one"), ("IMG_0001.HEIC", b"two")],
    ));
    assert_eq!(a.status, 200);
    thread::scope(|scope| {
        for i in 0..4u8 {
            let s = &s;
            scope.spawn(move || {
                let data = [b'p', i];
                let a = s.send(&upload(KEY, &[("IMG_0001.HEIC", &data)]));
                assert_eq!(a.status, 200, "{}", a.text());
            });
        }
    });
    let files = s.files();
    assert_eq!(files.len(), 6, "{files:?}");
    let mut got: Vec<Vec<u8>> = files.iter().map(|n| s.read(n)).collect();
    got.sort();
    let want: [&[u8]; 6] = [b"one", b"p\0", b"p\x01", b"p\x02", b"p\x03", b"two"];
    assert_eq!(got, want);
}

/// Focus 3: boundary bytes split over TLS records.
#[test]
fn split_boundary_keeps_the_bytes() {
    let s = start(|_, _| {});
    let data = b"a\r\n--Xy\r\n--XyQ\r\n-\r\n--\r\nz\r\n--X".to_vec();
    let body = multipart(&[("f.bin", &data)]);
    let h = head(KEY, &format!("Content-Length: {}\r\n", body.len()));
    for step in [1, 3, 7] {
        let mut c = s.connect();
        c.write_all(&h).unwrap();
        for piece in body.chunks(step) {
            c.write_all(piece).unwrap();
            c.flush().unwrap();
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(answer(&mut c).status, 200);
    }
    assert_eq!(s.files().len(), 3);
    for name in s.files() {
        assert_eq!(s.read(&name), data, "{name}");
    }
}

/// Focus 4: silent clients are cut and their slots freed.
#[test]
fn silent_clients_are_freed() {
    let s = start(|l, _| {
        l.conns = 3;
        l.head = Duration::from_millis(800);
    });
    let started = Instant::now();
    let mut silent: Vec<TcpStream> = (0..3).map(|_| s.tcp()).collect();
    // Over the limit: closed at once, no byte.
    let mut extra = s.tcp();
    assert_eq!(extra.read(&mut [0; 16]).unwrap_or(0), 0);
    assert!(started.elapsed() < Duration::from_millis(700));
    for tcp in &mut silent {
        assert_eq!(tcp.read(&mut [0; 16]).unwrap(), 0);
    }
    assert!(started.elapsed() >= Duration::from_millis(700));
    wait_for("a free slot", || {
        let mut c = s.connect();
        if c.write_all(&upload(KEY, &[("a", b"1")])).is_err() {
            return false;
        }
        let mut raw = Vec::new();
        let _ = c.read_to_end(&mut raw);
        raw.starts_with(b"HTTP/1.1 200")
    });
    assert_eq!(s.files(), ["a"]);
}

/// Focus 5: hostile names stay in the dir.
#[test]
fn hostile_names_stay_inside() {
    let s = start(|l, _| l.max_files = 10);
    let long = "a".repeat(5000);
    let names = [
        "../../.bashrc",
        "C:\\\\x\\\\a.txt",
        "nu\0l",
        "\u{1f600}.jpg",
        &long,
        "/etc/passwd",
        "..",
    ];
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (*n, &b"x"[..])).collect();
    let a = s.send(&upload(KEY, &files));
    assert_eq!(a.status, 200, "{}", a.text());
    let got = s.files();
    assert_eq!(got.len(), names.len(), "{got:?}");
    for want in ["bashrc", "a.txt", "nul", "\u{1f600}.jpg", "passwd"] {
        assert!(got.iter().any(|n| n == want), "{want}: {got:?}");
    }
    assert!(got.iter().all(|n| n.len() <= 200 && !n.starts_with('.')));
    let outside = std::fs::read_dir(s.root.path()).unwrap().count();
    assert_eq!(outside, 2, "only `in` and `auth`");
}

#[test]
fn wrong_key_answers_without_the_body() {
    let s = start(|_, _| {});
    for request in [
        head("nope", "Content-Length: 1000000\r\n"),
        b"POST /drop HTTP/1.1\r\nContent-Length: 5\r\n\r\n".to_vec(),
    ] {
        let a = s.send(&request);
        assert_eq!(a.status, 401);
        assert!(a.text().starts_with(r#"{"error":"#));
    }
    assert!(s.files().is_empty());
}

#[test]
fn answer_is_readable_while_the_client_still_sends() {
    let s = start(|l, _| l.linger = Duration::from_secs(1));
    let mut c = s.connect();
    c.write_all(&head("nope", "Content-Length: 8000000\r\n"))
        .unwrap();
    c.flush().unwrap();
    let chunk = [0u8; 16 * 1024];
    c.sock.set_nonblocking(true).unwrap();
    let readable = |tcp: &TcpStream| tcp.peek(&mut [0]).is_ok_and(|n| n > 0);
    for _ in 0..64 {
        if readable(&c.sock) {
            break;
        }
        c.sock.set_nonblocking(false).unwrap();
        if c.write_all(&chunk).is_err() {
            break;
        }
        c.sock.set_nonblocking(true).unwrap();
    }
    c.sock.set_nonblocking(false).unwrap();
    assert_eq!(answer(&mut c).status, 401);
}

#[test]
fn plain_http_gets_no_answer() {
    let s = start(|_, _| {});
    let mut tcp = s.tcp();
    tcp.write_all(&upload(KEY, &[("a", b"1")])).unwrap();
    let mut raw = Vec::new();
    let _ = tcp.read_to_end(&mut raw);
    assert!(!raw.starts_with(b"HTTP"), "{raw:?}");
    assert!(s.files().is_empty());
}

#[test]
fn key_rotates_while_running() {
    let s = start(|_, _| {});
    assert_eq!(s.send(&upload(KEY, &[("a", b"1")])).status, 200);
    s.set_auth(&hash("newkey"));
    assert_eq!(s.send(&upload(KEY, &[("b", b"1")])).status, 401);
    assert_eq!(s.send(&upload("newkey", &[("c", b"1")])).status, 200);
    assert_eq!(s.files(), ["a", "c"]);
}

#[test]
fn bad_auth_file_is_500() {
    let s = start(|_, _| {});
    for text in ["", "secretcontent", &hash(KEY).to_uppercase()] {
        s.set_auth(text);
        let a = s.send(&upload(KEY, &[("a", b"1")]));
        assert_eq!(a.status, 500);
        assert!(!a.text().contains("secretcontent"));
    }
    std::fs::remove_file(s.root.path().join("auth")).unwrap();
    assert_eq!(s.send(&upload(KEY, &[("a", b"1")])).status, 500);
    assert!(s.files().is_empty());
}

#[test]
fn slow_head_is_cut_at_the_deadline() {
    let s = start(|l, _| l.head = Duration::from_millis(600));
    let started = Instant::now();
    let mut c = s.connect();
    c.write_all(b"POST /drop HTTP/1.1\r\nX-Slow: ").unwrap();
    c.flush().unwrap();
    loop {
        assert!(started.elapsed() < Duration::from_secs(3), "not cut");
        thread::sleep(Duration::from_millis(20));
        if c.write_all(b"a").and_then(|()| c.flush()).is_err() {
            break;
        }
        c.sock.set_nonblocking(true).unwrap();
        let gone = match c.sock.peek(&mut [0]) {
            Ok(n) => n == 0,
            Err(e) => e.kind() != io::ErrorKind::WouldBlock,
        };
        c.sock.set_nonblocking(false).unwrap();
        if gone {
            break;
        }
    }
    assert!(started.elapsed() >= Duration::from_millis(500));
}

#[test]
fn other_routes_are_404() {
    let s = start(|_, _| {});
    for line in ["GET /", "GET /drop", "POST /ca.crt", "PUT /drop"] {
        let request = format!("{line} HTTP/1.1\r\nX-Drop-Key: {KEY}\r\n\r\n");
        assert_eq!(s.send(request.as_bytes()).status, 404, "{line}");
    }
    assert_eq!(s.send(b"nonsense\r\n\r\n").status, 400);
}

#[test]
fn ca_certificate_needs_no_key() {
    let s = start(|_, _| {});
    let a = s.send(b"GET /ca.crt HTTP/1.1\r\n\r\n");
    assert_eq!(a.status, 200);
    assert!(
        a.head
            .contains("Content-Type: application/x-x509-ca-cert\r\n"),
        "{}",
        a.head
    );
    assert_eq!(a.body, [0x30, 0x82, 0, 1, 2, 255]);
}

#[test]
fn too_large_is_413() {
    let s = start(|_, c| c.max_bytes = 1000);
    let data = [1u8; 2000];
    let a = s.send(&head(KEY, "Content-Length: 1001\r\n"));
    assert_eq!(a.status, 413);
    let a = s.send(&chunked(KEY, &multipart(&[("a", &data)]), 100));
    assert_eq!(a.status, 413, "{}", a.text());
    wait_for("cleanup", || s.files().is_empty());
}

#[test]
fn request_errors() {
    let s = start(|_, _| {});
    let no_length = head(KEY, "");
    assert_eq!(s.send(&no_length).status, 411);
    let plain = format!(
        "POST /drop HTTP/1.1\r\nX-Drop-Key: {KEY}\r\nContent-Type: text/plain\r\n\
         Content-Length: 0\r\n\r\n"
    );
    assert_eq!(s.send(plain.as_bytes()).status, 400);
    let a = s.send(&upload(KEY, &[]));
    assert_eq!(a.status, 400);
    assert_eq!(a.text(), r#"{"error":"no file in the request"}"#);
    let six: [(&str, &[u8]); 6] = [("a", b"1"); 6];
    assert_eq!(s.send(&upload(KEY, &six)).status, 413);
    let mut bad = head(KEY, "Content-Length: 4\r\n");
    bad.extend_from_slice(b"junk");
    assert_eq!(s.send(&bad).status, 400);
    assert!(s.files().is_empty());
}

#[test]
fn idle_upload_is_408() {
    let s = start(|l, _| l.idle = Duration::from_millis(400));
    let mut request = upload(KEY, &[("a", &[1; 100])]);
    request.truncate(request.len() - 50);
    assert_eq!(s.send(&request).status, 408);
    wait_for("cleanup", || s.files().is_empty());
}

#[test]
fn wrong_keys_are_throttled() {
    let s = start(|_, _| {});
    let wrong = head("nope", "Content-Length: 0\r\n");
    for _ in 0..4 {
        assert_eq!(s.send(&wrong).status, 401);
    }
    // A right key before the 5th failure resets.
    assert_eq!(s.send(&upload(KEY, &[("a", b"1")])).status, 200);
    for _ in 0..4 {
        assert_eq!(s.send(&wrong).status, 401);
    }
    let a = s.send(&wrong);
    assert_eq!(a.status, 429);
    assert!(a.head.lines().any(|l| l == "Retry-After: 1"), "{}", a.head);
    // Blocked: the right key is not looked at.
    let a = s.send(&upload(KEY, &[("b", b"1")]));
    assert_eq!(a.status, 429);
    assert!(a.head.lines().any(|l| l == "Retry-After: 1"), "{}", a.head);
    assert_eq!(s.files(), ["a"]);
}

#[test]
fn busy_is_503() {
    let s = start(|l, _| l.uploads = 1);
    let request = upload(KEY, &[("a", &[1; 100])]);
    let (first, rest) = request.split_at(request.len() - 50);
    let mut c = s.connect();
    c.write_all(first).unwrap();
    c.flush().unwrap();
    wait_for("a part", || s.files().len() == 1);
    let a = s.send(&upload(KEY, &[("b", b"1")]));
    assert_eq!(a.status, 503);
    assert!(a.head.lines().any(|l| l == "Retry-After: 5"), "{}", a.head);
    c.write_all(rest).unwrap();
    c.flush().unwrap();
    assert_eq!(answer(&mut c).status, 200);
    // The slot is free again.
    assert_eq!(s.send(&upload(KEY, &[("b", b"1")])).status, 200);
}

#[test]
fn full_disk_is_507() {
    let s = start(|l, _| {
        l.keep_free = u64::MAX;
        l.free = store::free_bytes;
    });
    assert_eq!(s.send(&upload(KEY, &[("a", b"1")])).status, 507);
    let a = s.send(&chunked(KEY, &multipart(&[("a", b"1")]), 100));
    assert_eq!(a.status, 507);
    assert!(s.files().is_empty());
}

/// The disk fills up while the second part is written.
#[test]
fn disk_full_in_the_middle_leaves_nothing() {
    static CHECKS: AtomicUsize = AtomicUsize::new(0);
    let s = start(|l, _| {
        l.keep_free = 1;
        l.free = |_| match CHECKS.fetch_add(1, Ordering::SeqCst) {
            0..5 => Ok(u64::MAX),
            _ => Ok(0),
        };
    });
    let big = vec![7u8; 200_000];
    let body = multipart(&[("a", b"1"), ("b", &big)]);
    let a = s.send(&chunked(KEY, &body, 1000));
    assert_eq!(a.status, 507);
    assert!(CHECKS.load(Ordering::SeqCst) > 5);
    assert!(s.files().is_empty());
}

#[test]
fn body_sent_with_a_wrong_key_is_not_saved() {
    let s = start(|_, _| {});
    assert_eq!(s.send(&upload("nope", &[("a", b"1")])).status, 401);
    assert!(s.files().is_empty());
}

#[test]
fn parallel_wrong_keys_count_one_by_one() {
    let s = start(|_, _| {});
    let request = head("nope", "Content-Length: 0\r\n");
    let codes: Vec<u16> = thread::scope(|t| {
        let all: Vec<_> = (0..12)
            .map(|_| t.spawn(|| s.send(&request).status))
            .collect();
        all.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(codes.iter().filter(|&&c| c == 401).count(), 4, "{codes:?}");
    assert_eq!(codes.iter().filter(|&&c| c == 429).count(), 8, "{codes:?}");
}

#[test]
fn expect_continue_comes_after_the_key() {
    let s = start(|_, _| {});
    let expect = "Content-Length: 100\r\nExpect: 100-continue\r\n";
    assert_eq!(s.send(&head("nope", expect)).status, 401);

    let body = multipart(&[("a", b"1")]);
    let mut c = s.connect();
    let extra = format!("Content-Length: {}\r\nExpect: 100-continue\r\n", body.len());
    c.write_all(&head(KEY, &extra)).unwrap();
    c.flush().unwrap();
    let want = b"HTTP/1.1 100 Continue\r\n\r\n";
    let mut got = [0; 25];
    c.read_exact(&mut got).unwrap();
    assert_eq!(&got, want);
    c.write_all(&body).unwrap();
    c.flush().unwrap();
    assert_eq!(answer(&mut c).status, 200);
}

#[test]
fn files_stay_when_the_client_leaves() {
    let s = start(|_, _| {});
    let mut c = s.connect();
    c.write_all(&upload(KEY, &[("a", b"1")])).unwrap();
    c.flush().unwrap();
    drop(c);
    wait_for("the file", || s.files() == ["a"]);
}

#[test]
fn one_address_cannot_take_every_slot() {
    let peers = Peers::default();
    let (a, b) = ("10.0.0.1".parse().unwrap(), "10.0.0.2".parse().unwrap());
    let first = PeerSlot::take(&peers, a, 2).unwrap();
    let _second = PeerSlot::take(&peers, a, 2).unwrap();
    assert!(PeerSlot::take(&peers, a, 2).is_none());
    drop(PeerSlot::take(&peers, b, 2).unwrap());
    drop(first);
    assert!(PeerSlot::take(&peers, a, 2).is_some());
    assert_eq!(peers.lock().unwrap().len(), 1);

    let s = start(|l, _| l.per_ip = 1);
    let _held = s.tcp();
    assert_eq!(s.tcp().read(&mut [0; 16]).unwrap_or(0), 0);
}

#[test]
fn a_public_peer_gets_no_byte() {
    let root = tempfile::tempdir().unwrap();
    let (tls, _) = tls_pair();
    let ctx = Ctx {
        dir: root.path().to_path_buf(),
        max_bytes: 1,
        auth_file: root.path().join("auth"),
        ca_der: Vec::new(),
        notify: false,
    };
    let shared = Arc::new(Shared::new(tls, ctx, limits()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client.set_read_timeout(Some(CAP)).unwrap();
    let (tcp, _) = listener.accept().unwrap();
    admit(&shared, tcp, "8.8.8.8:5000".parse().unwrap());
    assert_eq!(client.read(&mut [0; 16]).unwrap(), 0);
    assert_eq!(shared.conns.load(Ordering::SeqCst), 0);
}

#[test]
fn accept_errors_give_up_after_50_in_a_row() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let calls = AtomicUsize::new(0);
    let mut handled = 0;
    let result = accept_loop(
        || {
            if calls.fetch_add(1, Ordering::SeqCst) == 49 {
                let _client = TcpStream::connect(addr)?;
                listener.accept()
            } else {
                Err(io::Error::from(io::ErrorKind::ConnectionAborted))
            }
        },
        |_, _| handled += 1,
        Duration::ZERO,
    );
    assert!(result.is_err());
    assert_eq!((handled, calls.into_inner()), (1, 100));
}

#[test]
fn notify_text_lists_three_names_escaped() {
    let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(notify_text(&names(&["a"])), "1 file from iPhone\na");
    assert_eq!(
        notify_text(&names(&["<b>&", "2", "3", "4", "5"])),
        "5 files from iPhone\n&lt;b&gt;&amp;, 2, 3, +2"
    );
}
