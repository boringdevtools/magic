//! `magic drop setup|key|run|status|config` against a fake HOME, systemctl and qrencode.

use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::common::{code, err, out};

struct W {
    tmp: TempDir,
}

impl W {
    /// A world whose PATH holds only fakes, so the host is never touched.
    fn new() -> W {
        let w = W {
            tmp: tempfile::tempdir().unwrap(),
        };
        for d in ["home", "config", "state", "bin"] {
            fs::create_dir_all(w.p(d)).unwrap();
        }
        // Every fake records its argv and environment.
        let record = format!(
            "PATH=/usr/bin:/bin\necho \"${{0##*/}} $*\" >> '{}'\nenv >> '{}'",
            w.p("argv.log").display(),
            w.p("env.log").display()
        );
        w.fake("systemctl", &record);
        w.fake("loginctl", &format!("{record}\necho Linger=yes"));
        w.fake(
            "qrencode",
            &format!("{record}\ncat >> '{}'\necho FAKEQR", w.p("qr.in").display()),
        );
        w
    }

    fn fake(&self, name: &str, body: &str) {
        let path = self.p("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn p(&self, n: &str) -> PathBuf {
        self.tmp.path().join(n)
    }

    fn state(&self, n: &str) -> PathBuf {
        self.p("state/magic/drop").join(n)
    }

    fn read(&self, n: &str) -> String {
        fs::read_to_string(self.p(n)).unwrap_or_default()
    }

    fn config(&self, text: &str) {
        fs::create_dir_all(self.p("config/magic")).unwrap();
        fs::write(self.p("config/magic/drop.toml"), text).unwrap();
    }

    fn magic(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.arg("drop")
            .args(args)
            .env_clear()
            .env("HOME", self.p("home"))
            .env("XDG_CONFIG_HOME", self.p("config"))
            .env("XDG_STATE_HOME", self.p("state"))
            .env("PATH", self.p("bin"))
            .env("USER", "tester");
        c
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.magic(args);
        assert_eq!(code(&o), 0, "{args:?}: {}{}", out(&o), err(&o));
        out(&o)
    }
}

/// The 26-character base32 key printed on its own line.
fn key_in(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| l.len() == 26 && l.bytes().all(|c| matches!(c, b'a'..=b'z' | b'2'..=b'7')))
        .unwrap_or_else(|| panic!("no key in:\n{text}"))
        .to_string()
}

fn hash_line(key: &str) -> String {
    let hex: String = Sha256::digest(key.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    hex + "\n"
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

/// The first `https://….local:<port>/ca.crt` of the guide, as (host, port).
fn ca_url(text: &str) -> (String, String) {
    let url = text
        .split_whitespace()
        .find(|w| w.starts_with("https://") && w.ends_with("/ca.crt"))
        .unwrap();
    let authority = url
        .trim_start_matches("https://")
        .trim_end_matches("/ca.crt");
    let (host, port) = authority.rsplit_once(':').unwrap();
    (host.to_string(), port.to_string())
}

#[test]
fn setup_writes_state_and_prints_the_guide() {
    let w = W::new();
    let text = w.ok(&["setup"]);
    for f in ["ca.der", "cert.pem", "key.pem", "auth"] {
        assert_eq!(mode(&w.state(f)), 0o600, "{f}");
    }
    assert_eq!(mode(&w.p("state/magic/drop")), 0o700);
    let key = key_in(&text);
    assert_eq!(
        fs::read_to_string(w.state("auth")).unwrap(),
        hash_line(&key)
    );
    let fingerprint: Vec<String> = Sha256::digest(fs::read(w.state("ca.der")).unwrap())
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    assert!(text.contains(&fingerprint.join(":")), "{text}");
    let (host, port) = ca_url(&text);
    assert!(host.ends_with(".local"), "{host}");
    assert_eq!(port, "53318");
    assert!(text.contains("FAKEQR"));
    assert_eq!(
        w.read("qr.in"),
        format!("https://{host}:{port}/ca.crt{key}")
    );
    assert!(!w.read("argv.log").contains("systemctl"), "no unit yet");
}

#[test]
fn rerun_keeps_and_force_replaces() {
    let w = W::new();
    let first = key_in(&w.ok(&["setup"]));
    let ca = fs::read(w.state("ca.der")).unwrap();
    let auth = fs::read(w.state("auth")).unwrap();

    let again = w.ok(&["setup", "--host", "nas.example"]);
    assert!(!again.contains(&first));
    assert!(again.contains("--force") && again.contains("nas.example"));
    assert!(again.contains("magic drop key"));
    assert_eq!(fs::read(w.state("ca.der")).unwrap(), ca);
    assert_eq!(fs::read(w.state("auth")).unwrap(), auth);

    let forced = w.ok(&["setup", "--force", "--host", "nas.example"]);
    assert_ne!(key_in(&forced), first);
    assert!(forced.contains("https://nas.example:53318/ca.crt"));
    assert_ne!(fs::read(w.state("ca.der")).unwrap(), ca);
    assert_ne!(fs::read(w.state("auth")).unwrap(), auth);
}

#[test]
fn key_rotates_and_stays_out_of_children() {
    let w = W::new();
    let first = key_in(&w.ok(&["setup"]));
    let o = w.magic(&["key"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let second = key_in(&out(&o));
    assert_ne!(first, second);
    assert_eq!(
        fs::read_to_string(w.state("auth")).unwrap(),
        hash_line(&second)
    );
    assert!(w.read("qr.in").ends_with(&second));
    for key in [&first, &second] {
        assert!(!w.read("argv.log").contains(key.as_str()));
        assert!(!w.read("env.log").contains(key.as_str()));
        assert!(!err(&o).contains(key.as_str()));
    }
}

#[test]
fn works_without_qrencode_and_systemctl() {
    let w = W::new();
    fs::remove_file(w.p("bin/qrencode")).unwrap();
    fs::remove_file(w.p("bin/systemctl")).unwrap();
    let text = w.ok(&["setup"]);
    assert!(!text.contains("QR code"));
    key_in(&text);
}

#[test]
fn missing_setup_is_exit_1_with_a_hint() {
    let w = W::new();
    for args in [&[][..], &["run"], &["key"]] {
        let o = w.magic(args);
        assert_eq!(code(&o), 1, "{args:?}");
        assert!(err(&o).contains("magic drop setup"), "{}", err(&o));
        assert!(out(&o).is_empty());
    }
    assert!(!w.p("state/magic/drop").exists());
}

#[test]
fn usage_errors_are_exit_2() {
    let w = W::new();
    for args in [
        &["nope"][..],
        &["setup", "--host"],
        &["setup", "--host", "a b"],
        &["setup", "--bogus"],
        &["key", "x"],
        &["run", "--plain"],
        &["status", "x"],
        &["install", "x"],
    ] {
        let o = w.magic(args);
        assert_eq!(code(&o), 2, "{args:?}: {}", err(&o));
    }
    assert!(!w.p("state/magic/drop").exists());
    for args in [&["--help"][..], &["-h"], &["help"], &["setup", "--help"]] {
        assert!(w.ok(args).contains("usage: magic drop"), "{args:?}");
    }
}

#[test]
fn config_and_status() {
    let w = W::new();
    w.config("port = 6000\nmax_mb = 0\n");
    let o = w.magic(&["config"]);
    assert_eq!(code(&o), 0);
    assert!(out(&o).contains("config/magic/drop.toml"));
    assert!(out(&o).contains("port = 6000") && out(&o).contains("max_mb = 4096"));
    assert_eq!(err(&o).lines().count(), 1, "{}", err(&o));
    assert!(err(&o).contains("drop.toml: max_mb:"));

    assert!(w.ok(&["status"]).contains("magic drop setup"));
    w.ok(&["setup", "--host", "box.example"]);
    let text = w.ok(&["status"]);
    let downloads = w.p("home/Downloads").display().to_string();
    for want in [".local, box.example", "6000", &downloads, "not installed"] {
        assert!(text.contains(want), "{want}\n{text}");
    }
    let days = text
        .lines()
        .find_map(|l| l.strip_prefix("certificate: expires in "))
        .and_then(|l| l.split(' ').next())
        .and_then(|n| n.parse::<u32>().ok())
        .unwrap();
    assert!((817..=819).contains(&days), "{days}");
}

#[test]
fn a_missing_or_foreign_private_key_is_not_healthy() {
    let w = W::new();
    w.ok(&["setup"]);
    let file = w.state("key.pem");
    let old = fs::read(&file).unwrap();
    w.ok(&["setup", "--force"]);
    for broken in [Some(old), None] {
        match broken {
            Some(other) => fs::write(&file, other).unwrap(),
            None => fs::remove_file(&file).unwrap(),
        }
        let text = w.ok(&["status"]);
        assert!(text.contains("certificate: broken"), "{text}");
        assert!(!text.contains("expires in"), "{text}");
        let o = w.magic(&["install"]);
        assert_eq!(code(&o), 1);
        assert!(err(&o).contains("magic drop setup"), "{}", err(&o));
    }
}

#[test]
fn run_creates_the_dir_and_reports_a_taken_port() {
    let w = W::new();
    let taken = TcpListener::bind("0.0.0.0:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    w.config(&format!("port = {port}\ndir = \"~/in/sub\"\n"));
    w.ok(&["setup"]);
    let o = w.magic(&["run"]);
    assert_eq!(code(&o), 1);
    assert!(
        err(&o).contains(&format!("cannot listen on port {port}")),
        "{}",
        err(&o)
    );
    assert!(w.p("home/in/sub").is_dir());
}

/// Kills the receiver when a test ends or panics.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// One request to the receiver as the phone sends it: trust only `ca.der`, check the name.
fn send(w: &W, host: &str, port: u16, request: &str) -> String {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(fs::read(w.state("ca.der")).unwrap()))
        .unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let start = Instant::now();
    let tcp = loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(tcp) => break tcp,
            Err(e) if start.elapsed().as_secs() > 10 => panic!("no receiver: {e}"),
            Err(_) => sleep(Duration::from_millis(20)),
        }
    };
    tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let name = ServerName::try_from(host.to_string()).unwrap();
    let conn = ClientConnection::new(Arc::new(config), name).unwrap();
    let mut tls = StreamOwned::new(conn, tcp);
    tls.write_all(request.as_bytes()).unwrap();
    let mut answer = Vec::new();
    let _ = tls.read_to_end(&mut answer);
    String::from_utf8_lossy(&answer).into_owned()
}

fn upload(host: &str, key: &str) -> String {
    let body = "--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"IMG_1.txt\"\r\n\r\nhello\r\n--B--\r\n";
    format!(
        "POST /drop HTTP/1.1\r\nHost: {host}\r\nX-Drop-Key: {key}\r\nContent-Type: multipart/form-data; boundary=B\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// The way of a real phone: `setup`, `run`, upload, wrong key, new key.
#[test]
fn setup_run_upload_end_to_end() {
    let w = W::new();
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    w.config(&format!("port = {port}\ndir = \"~/in\"\nnotify = false\n"));
    let guide = w.ok(&["setup"]);
    let (host, _) = ca_url(&guide);
    let key = key_in(&guide);

    // Left by a killed run.
    let dir = w.p("home/in");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".magic-drop-0.part"), b"x").unwrap();

    let mut run = w.command(&["run"]);
    let _running = Running(run.stderr(Stdio::null()).spawn().unwrap());

    let post = |key: &str| send(&w, &host, port, &upload(&host, key));
    assert!(post(&key).starts_with("HTTP/1.1 200"));
    assert!(post("wrong").starts_with("HTTP/1.1 401"));
    let new = key_in(&w.ok(&["key"]));
    assert!(post(&key).starts_with("HTTP/1.1 401"));
    assert!(post(&new).contains("IMG_1-2.txt"));

    let mut files: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["IMG_1-2.txt", "IMG_1.txt"]);
    assert_eq!(fs::read(dir.join("IMG_1.txt")).unwrap(), b"hello");
    assert_eq!(mode(&dir.join("IMG_1.txt")), 0o600);
}

/// In-memory handshake; the client trusts only `ca.der` and asks for `name`.
fn handshake(w: &W, name: &str) -> Result<(), rustls::Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(w.state("cert.pem"))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let key = PrivateKeyDer::from_pem_file(w.state("key.pem")).unwrap();
    let server = ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(fs::read(w.state("ca.der")).unwrap()))?;
    let client = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(name.to_string()).unwrap();
    let mut c = ClientConnection::new(Arc::new(client), name)?;
    let mut s = ServerConnection::new(Arc::new(server))?;
    for _ in 0..10 {
        let mut up = Vec::new();
        while c.wants_write() {
            c.write_tls(&mut up).unwrap();
        }
        let mut up = Cursor::new(up);
        while (up.position() as usize) < up.get_ref().len() {
            s.read_tls(&mut up).unwrap();
            s.process_new_packets()?;
        }
        let mut down = Vec::new();
        while s.wants_write() {
            s.write_tls(&mut down).unwrap();
        }
        let mut down = Cursor::new(down);
        while (down.position() as usize) < down.get_ref().len() {
            c.read_tls(&mut down).unwrap();
            c.process_new_packets()?;
        }
        if !c.is_handshaking() && !s.is_handshaking() {
            c.writer().flush().unwrap();
            return Ok(());
        }
    }
    panic!("handshake did not finish");
}

#[test]
fn certificate_from_setup_verifies_only_its_names() {
    let w = W::new();
    let text = w.ok(&["setup", "--host", "192.0.2.7", "--host", "box.example"]);
    let (local, _) = ca_url(&text);
    for name in [local.as_str(), "box.example", "192.0.2.7"] {
        handshake(&w, name).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    assert!(handshake(&w, "other.example").is_err());
    assert!(handshake(&w, "192.0.2.8").is_err());
}

#[test]
fn install_writes_the_unit_and_uninstall_removes_it() {
    let w = W::new();
    let o = w.magic(&["install"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("magic drop setup"), "{}", err(&o));

    w.config("dir = \"~/In box 100%\"\n");
    let key = key_in(&w.ok(&["setup"]));
    fs::remove_file(w.p("argv.log")).unwrap();
    let o = w.magic(&["install"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let unit = w.p("config/systemd/user/magic-drop.service");
    let text = fs::read_to_string(&unit).unwrap();
    let exe = env!("CARGO_BIN_EXE_magic");
    assert!(
        text.contains(&format!("ExecStart=:\"{exe}\" drop run\n")),
        "{text}"
    );
    let dir = w.p("home/In box 100%");
    assert!(dir.is_dir());
    assert!(text.contains(&format!(
        "ReadWritePaths=\"{}\" \"{}\"\n",
        dir.display().to_string().replace('%', "%%"),
        w.p("state/magic/drop").display()
    )));
    let argv = w.read("argv.log");
    let reload = argv.find("systemctl --user daemon-reload").unwrap();
    let enable = argv
        .find("systemctl --user enable --now magic-drop.service")
        .unwrap();
    assert!(reload < enable);
    assert!(!err(&o).contains("lingering"));
    assert!(!argv.contains(&key) && !text.contains(&key));

    // Same text again is fine; a changed unit needs --force.
    w.ok(&["install"]);
    fs::write(&unit, "mine\n").unwrap();
    let o = w.magic(&["install"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("--force"), "{}", err(&o));
    assert_eq!(fs::read_to_string(&unit).unwrap(), "mine\n");
    w.ok(&["install", "--force"]);
    assert_eq!(fs::read_to_string(&unit).unwrap(), text);

    // A running unit is restarted, so a changed folder takes effect.
    let argv = w.read("argv.log");
    assert!(
        argv.rfind("systemctl --user try-restart magic-drop.service")
            > argv.rfind("systemctl --user enable --now magic-drop.service")
    );

    // `setup` also brings a failed unit back.
    fs::remove_file(w.p("argv.log")).unwrap();
    w.ok(&["setup"]);
    let argv = w.read("argv.log");
    let reset = argv.find("systemctl --user reset-failed magic-drop.service");
    assert!(reset.is_some());
    assert!(reset < argv.find("systemctl --user restart magic-drop.service"));

    fs::remove_file(w.p("argv.log")).unwrap();
    w.ok(&["uninstall"]);
    assert!(!unit.exists());
    let argv = w.read("argv.log");
    let disable = argv
        .find("systemctl --user disable --now magic-drop.service")
        .unwrap();
    assert!(disable < argv.find("systemctl --user daemon-reload").unwrap());
    w.ok(&["uninstall"]);
}

#[test]
fn install_warns_without_linger_and_needs_systemctl() {
    let w = W::new();
    w.ok(&["setup"]);
    w.fake("loginctl", "echo Linger=no");
    let o = w.magic(&["install"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("enable-linger tester"), "{}", err(&o));
    fs::remove_file(w.p("bin/systemctl")).unwrap();
    let o = w.magic(&["install"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("systemctl not found"), "{}", err(&o));
}
