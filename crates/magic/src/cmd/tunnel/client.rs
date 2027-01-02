//! The connection to the relay, and the streams of the visitors in it. What a stream carries is
//! the visitor's TLS connection; it ends in `site.rs` on this computer.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use zeroize::Zeroizing;

use super::proto::{self, CHUNK, WINDOW};
use super::site::{self, Door};

const PING: Duration = Duration::from_secs(20);
/// Nothing heard for this long: the connection is dead.
const SILENT: Duration = Duration::from_secs(50);
/// The machine of the relay may have to start first.
const CONNECT: Duration = Duration::from_secs(30);
/// The name this computer asks for; it says nothing about the domain.
const SNI: &str = "relay.tunnel";
const IN_USE: &str = "is in use";

/// Where the relay is.
#[derive(Clone)]
pub struct Relay {
    /// `relay.tunnel.example.com`.
    pub host: String,
    /// A relay on this computer instead, for tests.
    pub local: Option<SocketAddr>,
    pub token: Arc<Zeroizing<String>>,
    /// The one certificate that the relay may show.
    pub cert: CertificateDer<'static>,
}

pub struct Job {
    pub relay: Relay,
    pub name: String,
    /// Random per run: the same run may take its name back after a lost connection.
    pub run: String,
    pub door: Arc<Door>,
}

pub type Socket = BufReader<TlsStream<TcpStream>>;

/// Why there is no connection.
#[derive(Debug)]
pub enum Refused {
    /// The relay said so; trying again does not help.
    Final(String),
    /// The network, or the relay for a moment.
    Later(String),
}

pub async fn connect(job: &Job) -> Result<Socket, Refused> {
    let me = Some((job.name.as_str(), job.run.as_str()));
    match hello(&job.relay, me).await {
        // A tunnel that has just ended may still be known there for a moment.
        Err(Refused::Final(e)) if e.contains(IN_USE) => {
            tokio::time::sleep(Duration::from_secs(1)).await;
            hello(&job.relay, me).await
        }
        r => r,
    }
}

/// `Ok` = the relay runs, is the right one and knows the token.
pub async fn status(relay: &Relay) -> Result<(), Refused> {
    hello(relay, None).await.map(|_| ())
}

async fn hello(relay: &Relay, share: Option<(&str, &str)>) -> Result<Socket, Refused> {
    tokio::time::timeout(CONNECT, dial(relay, share))
        .await
        .unwrap_or_else(|_| Err(Refused::Later("no answer from the relay".into())))
}

async fn dial(relay: &Relay, share: Option<(&str, &str)>) -> Result<Socket, Refused> {
    let later = |e: &dyn std::fmt::Display| Refused::Later(e.to_string());
    let tcp = match relay.local {
        Some(at) => TcpStream::connect(at).await,
        None => TcpStream::connect((relay.host.as_str(), 443)).await,
    }
    .map_err(|e| later(&format!("cannot reach {}: {e}", relay.host)))?;
    let _ = tcp.set_nodelay(true);
    let config = pinned(relay.cert.clone()).map_err(|e| later(&e))?;
    let name = ServerName::try_from(SNI).map_err(|e| later(&e))?;
    let tls = TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(|e| {
            let wrong = e
                .get_ref()
                .and_then(|e| e.downcast_ref::<rustls::Error>())
                .is_some_and(|e| matches!(e, rustls::Error::InvalidCertificate(_)));
            if wrong {
                Refused::Final(
                    "this is not your relay (another certificate). If you set it up again on another computer, get the ee file `tunnel` from there".into(),
                )
            } else {
                later(&e)
            }
        })?;
    let mut ws = BufReader::new(tls);
    let mut say = serde_json::json!({ "version": proto::VERSION, "token": relay.token.as_str() });
    if let Some((name, run)) = share {
        say["name"] = name.into();
        say["run"] = run.into();
    }
    let say = Zeroizing::new(proto::frame(
        proto::HELLO,
        0,
        &Zeroizing::new(say.to_string().into_bytes()),
    ));
    ws.write_all(&say).await.map_err(|e| later(&e))?;
    ws.flush().await.map_err(|e| later(&e))?;
    let answer = proto::read(&mut ws).await.map_err(|e| later(&e))?;
    match (answer.kind, answer.payload.as_slice()) {
        (proto::HELLO, _) => Ok(ws),
        (_, b"token") => Err(Refused::Final(
            "the relay does not accept this token: run `magic tunnel setup` again".into(),
        )),
        (_, b"in use") => Err(Refused::Final(format!(
            "the name {} {IN_USE} by another `magic tunnel`",
            share.map_or("", |s| s.0)
        ))),
        _ => Err(Refused::Final(
            "the relay has another version: run `magic tunnel setup` again".into(),
        )),
    }
}

/// TLS that trusts exactly one certificate.
fn pinned(cert: CertificateDer<'static>) -> Result<rustls::ClientConfig, rustls::Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let pin = Pin {
        cert,
        algorithms: provider.signature_verification_algorithms,
    };
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(pin))
        .with_no_client_auth())
}

#[derive(Debug)]
struct Pin {
    cert: CertificateDer<'static>,
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl rustls::client::danger::ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        shown: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if shown.as_ref() == self.cert.as_ref() {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::CertificateError::ApplicationVerificationFailure.into())
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.3 only".into()))
    }

    /// The relay must also have the key of the certificate.
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

type Out = mpsc::Sender<Vec<u8>>;

enum Event {
    Data(Vec<u8>),
    End,
}

/// What the reader knows about an open stream.
struct Stream {
    events: mpsc::UnboundedSender<Event>,
    /// Bytes the visitor can still take.
    credit: Arc<Semaphore>,
    /// Bytes that this side has not taken yet.
    held: Arc<AtomicUsize>,
    task: tokio::task::AbortHandle,
}

type Streams = Arc<Mutex<HashMap<u32, Stream>>>;

fn locked(s: &Streams) -> std::sync::MutexGuard<'_, HashMap<u32, Stream>> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// Passes connections until the one to the relay ends. Returns why it did.
pub async fn serve(job: &Job, ws: Socket) -> String {
    let (mut source, mut sink) = tokio::io::split(ws);
    let (out, mut queue) = mpsc::channel::<Vec<u8>>(64);
    let streams: Streams = Arc::default();
    let began = Instant::now();
    let heard = AtomicU64::new(0);
    let writer = async {
        while let Some(frame) = queue.recv().await {
            if let Err(e) = sink.write_all(&frame).await {
                return e.to_string();
            }
            if queue.is_empty()
                && let Err(e) = sink.flush().await
            {
                return e.to_string();
            }
        }
        String::new()
    };
    let reader = async {
        loop {
            match proto::read(&mut source).await {
                Ok(f) => {
                    heard.store(began.elapsed().as_secs(), Ordering::Relaxed);
                    on_frame(&job.door, &streams, &out, f);
                }
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return "the relay closed the connection".into();
                }
                Err(e) => return e.to_string(),
            }
        }
    };
    let watch = async {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        let (mut pinged, mut clock) = (Instant::now(), SystemTime::now());
        loop {
            tick.tick().await;
            // `Instant` stands still while the computer sleeps, this clock does not.
            let slept = clock.elapsed().unwrap_or_default() > Duration::from_secs(40);
            clock = SystemTime::now();
            let quiet = began.elapsed().as_secs() - heard.load(Ordering::Relaxed);
            if slept || quiet > SILENT.as_secs() {
                return "the connection was silent".to_owned();
            }
            if pinged.elapsed() >= PING {
                pinged = Instant::now();
                // A full queue means that data flows; no ping needed.
                let _ = out.try_send(proto::frame(proto::PING, 0, &[]));
            }
        }
    };
    let why = tokio::select! {
        why = writer => why,
        why = reader => why,
        why = watch => why,
    };
    for (_, s) in locked(&streams).drain() {
        s.task.abort();
    }
    why
}

fn on_frame(door: &Arc<Door>, streams: &Streams, out: &Out, f: proto::Frame) {
    let id = f.id;
    let mut all = locked(streams);
    if f.kind == proto::OPEN {
        let ip = serde_json::from_slice::<serde_json::Value>(&f.payload)
            .ok()
            .and_then(|v| v["ip"].as_str()?.parse::<std::net::IpAddr>().ok())
            .map_or(String::new(), |ip| ip.to_canonical().to_string());
        let (events, inbox) = mpsc::unbounded_channel();
        let credit = Arc::new(Semaphore::new(WINDOW));
        let held = Arc::new(AtomicUsize::new(0));
        let pipe = Pipe {
            id,
            out: out.clone(),
            credit: credit.clone(),
            held: held.clone(),
        };
        let (door, map) = (door.clone(), streams.clone());
        // The lock is held until the stream is in the map, so the task cannot leave before.
        let task = tokio::spawn(async move {
            pipe.run(door, ip, inbox).await;
            locked(&map).remove(&id);
        })
        .abort_handle();
        let stream = Stream {
            events,
            credit,
            held,
            task,
        };
        if let Some(old) = all.insert(id, stream) {
            old.task.abort();
        }
        return;
    }
    let Some(s) = all.get(&id) else { return };
    match f.kind {
        proto::DATA => {
            let size = f.payload.len();
            if s.held.fetch_add(size, Ordering::Relaxed) + size > WINDOW {
                // The relay does not keep to the window.
                s.task.abort();
                all.remove(&id);
            } else {
                let _ = s.events.send(Event::Data(f.payload));
            }
        }
        proto::END => {
            let _ = s.events.send(Event::End);
        }
        proto::RESET => {
            s.task.abort();
            all.remove(&id);
        }
        proto::CREDIT => {
            let n = f
                .payload
                .as_slice()
                .try_into()
                .map_or(0, u32::from_be_bytes) as usize;
            if s.credit.available_permits() + n <= WINDOW {
                s.credit.add_permits(n);
            }
        }
        _ => {}
    }
}

/// Carries one stream between the frames and the door of the site.
struct Pipe {
    id: u32,
    out: Out,
    credit: Arc<Semaphore>,
    held: Arc<AtomicUsize>,
}

impl Pipe {
    async fn run(self, door: Arc<Door>, ip: String, mut inbox: mpsc::UnboundedReceiver<Event>) {
        let (near, far) = tokio::io::duplex(4 * CHUNK);
        let (mut from_site, mut to_site) = tokio::io::split(near);
        let id = self.id;
        let inward = async {
            while let Some(event) = inbox.recv().await {
                let Event::Data(bytes) = event else { break };
                if to_site.write_all(&bytes).await.is_err() {
                    break;
                }
                self.held.fetch_sub(bytes.len(), Ordering::Relaxed);
                if self.out.send(proto::credit(id, bytes.len())).await.is_err() {
                    break;
                }
            }
            let _ = to_site.shutdown().await;
            std::future::pending::<()>().await
        };
        let outward = async {
            let mut buf = vec![0u8; CHUNK];
            loop {
                let n = from_site.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                let Ok(room) = self.credit.acquire_many(n as u32).await else {
                    return;
                };
                room.forget();
                let data = proto::frame(proto::DATA, id, &buf[..n]);
                if self.out.send(data).await.is_err() {
                    return;
                }
            }
            let _ = self.out.send(proto::frame(proto::END, id, &[])).await;
        };
        tokio::select! {
            _ = async { tokio::join!(site::visitor(door, far, ip), outward) } => {}
            () = inward => {}
        }
    }
}
