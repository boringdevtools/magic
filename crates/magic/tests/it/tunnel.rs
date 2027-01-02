//! `magic tunnel`. The whole way (relay, app, visitors) is `tests/tunnel/e2e.mjs`.

use std::path::Path;
use std::process::{Command, Output};

fn magic(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_magic"))
        .arg("tunnel")
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("MAGIC_EE_NO_TTY", "1")
        .output()
        .unwrap()
}

/// A self-signed certificate and its key, both base64.
fn certificate(name: &str) -> (String, String) {
    use base64::Engine;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let key = rcgen::KeyPair::generate().unwrap();
    let params = rcgen::CertificateParams::new(vec![name.into()]).unwrap();
    let cert = params.self_signed(&key).unwrap();
    (b64(cert.der()), b64(&key.serialize_der()))
}

#[test]
fn tunnel_end_to_end() {
    if Command::new("node").arg("--version").output().is_err() {
        assert!(std::env::var_os("CI").is_none(), "no node");
        eprintln!("skipped: needs node");
        return;
    }
    let (site, key) = certificate("*.tunnel.localhost");
    let (relay, relay_key) = certificate("relay.tunnel");
    let out = Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tunnel/e2e.mjs"))
        .arg(env!("CARGO_BIN_EXE_magic"))
        .env("MAGIC_TUNNEL_CERT", site)
        .env("MAGIC_TUNNEL_KEY", key)
        .env("MAGIC_TUNNEL_RELAY_CERT", relay)
        .env("RELAY_KEY", relay_key)
        .output()
        .unwrap();
    println!("{}", String::from_utf8_lossy(&out.stdout));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn tunnel_without_setup_says_what_to_do() {
    let home = tempfile::tempdir().unwrap();
    for args in [&["3000"][..], &["status"], &["3000", "--json"]] {
        let out = magic(home.path(), args);
        assert_eq!(out.status.code(), Some(3), "{args:?}");
        assert!(out.stdout.is_empty());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("magic tunnel setup --domain"), "{err}");
    }
}

#[test]
fn tunnel_setup_changes_nothing_without_a_yes() {
    let home = tempfile::tempdir().unwrap();
    let out = magic(home.path(), &["setup", "--domain", "example.com"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    for part in ["Fly.io", "*.tunnel.example.com", "Let's Encrypt", "dollars"] {
        assert!(err.contains(part), "{part}: {err}");
    }
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
}

/// Against stand-ins: an `npm` that installs a `cf` which keeps the records in a file, and a
/// Fly.io that writes down what it is asked. With a Pebble (Let's Encrypt's own test server) on
/// this computer the certificate is real, too: see `tests/tunnel/setup.sh`. Without one, setup
/// ends there.
#[test]
fn tunnel_setup_gives_the_relay_no_key_of_the_site() {
    use std::os::unix::fs::PermissionsExt;
    let node = Command::new("node").arg("--version").output();
    if node.is_err() {
        assert!(std::env::var_os("CI").is_none(), "no node");
        eprintln!("skipped: needs node");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fakes = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tunnel/fakes.mjs");
    let npm = format!(
        "#!/bin/sh\nmkdir -p node_modules/.bin\nprintf '#!/bin/sh\\nexec node \"{}\" cf \"{}\" \"$@\"\\n' > node_modules/.bin/cf\nchmod +x node_modules/.bin/cf\n",
        fakes.display(),
        tmp.path().display()
    );
    std::fs::write(bin.join("npm"), npm).unwrap();
    std::fs::set_permissions(bin.join("npm"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut fly = Command::new("node")
        .arg(&fakes)
        .arg("fly")
        .arg(tmp.path())
        // It ends with this pipe, so also when the test fails.
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut api = String::new();
    {
        use std::io::BufRead;
        std::io::BufReader::new(fly.stdout.take().unwrap())
            .read_line(&mut api)
            .unwrap();
    }
    let (api, relay) = api.trim().split_once(' ').unwrap();
    let w = super::common::World::new();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let pebble = std::env::var("PEBBLE_URL").ok();
    let run = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.arg("tunnel")
            .args(args)
            .env_clear()
            .env("HOME", w.home())
            .env("PATH", &path)
            .env("FLY_API_TOKEN", "fm2_test_token_of_fly")
            .env("MAGIC_TUNNEL_FLY_API", api)
            .env("MAGIC_TUNNEL_RELAY", relay)
            .env(
                "MAGIC_TUNNEL_ACME",
                pebble.as_deref().unwrap_or("https://localhost:1/dir"),
            )
            .env(
                "MAGIC_TUNNEL_ACME_CA",
                std::env::var("PEBBLE_CA").unwrap_or_default(),
            )
            .env(
                "CHALLTESTSRV",
                std::env::var("CHALLTESTSRV").unwrap_or_default(),
            )
            .env("MAGIC_EE_KEY", super::common::KEY)
            .env("MAGIC_EE_NO_KEYRING", "1")
            .env("MAGIC_EE_NO_CACHE", "1")
            .env("MAGIC_EE_NO_TTY", "1");
        c.output().unwrap()
    };
    let out = run(&["setup", "--domain", "example.test", "--yes"]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    let asked = std::fs::read_to_string(tmp.path().join("fly.log")).unwrap_or_default();
    let records = || std::fs::read_to_string(tmp.path().join("dns.json")).unwrap_or_default();
    let first = records();
    if pebble.is_some() {
        assert!(out.status.success(), "{err}\n{asked}");
        assert!(err.contains("Ready."), "{err}");
        // Again: nothing new is made, nothing is lost.
        let again = run(&["setup", "--domain", "example.test", "--yes"]);
        assert!(again.status.success());
        assert!(!String::from_utf8_lossy(&again.stderr).contains("Certificate from"));
        assert_eq!(records(), first);
        let renew = run(&["renew"]);
        assert!(
            renew.status.success(),
            "{}",
            String::from_utf8_lossy(&renew.stderr)
        );
        assert_eq!(records(), first, "the proof is gone, the rest is there");
        assert!(run(&["status"]).status.success());
        assert!(first.contains("validationmethods=dns-01; accounturi=https://"));
        assert!(run(&["remove", "--yes"]).status.success());
        assert_eq!(records(), "[]");
    } else {
        assert!(err.contains("Let's Encrypt"), "{err}\n{asked}");
    }
    drop(fly.stdin.take());
    let _ = fly.wait();
    for part in [
        r#"POST /v1/apps {"name":"magic-tunnel-"#,
        r#"{"type":"v4"}"#,
        r#"{"type":"v6"}"#,
        "\"TOKEN_SHA256\":\"",
        "\"RELAY_KEY\":\"",
        "\"min_secrets_version\":1",
    ] {
        assert!(asked.contains(part), "{part}\n{asked}");
    }
    assert!(first.contains("192.0.2.77") && first.contains("2001:db8::77"));
    assert!(!first.contains("\"proxied\":true"));
    // What Fly.io got: neither the token nor the key of the site.
    let keys = Command::new(env!("CARGO_BIN_EXE_magic"))
        .args(["env", "decrypt", "tunnel"])
        .env_clear()
        .env("HOME", w.home())
        .env("PATH", &path)
        .env("MAGIC_EE_KEY", super::common::KEY)
        .env("MAGIC_EE_NO_KEYRING", "1")
        .env("MAGIC_EE_NO_CACHE", "1")
        .env("MAGIC_EE_NO_TTY", "1")
        .output()
        .unwrap();
    let keys = String::from_utf8_lossy(&keys.stdout);
    let value = |name: &str| {
        let line = keys.lines().find_map(|l| l.strip_prefix(name));
        line.unwrap_or_else(|| panic!("no {name}")).to_owned()
    };
    let token = value("MAGIC_TUNNEL_TOKEN=");
    assert!(token.len() == 64 && !asked.contains(&token) && !err.contains(&token));
    let key = value("MAGIC_TUNNEL_KEY=");
    assert_eq!(key.is_empty(), pebble.is_none());
    assert!(key.is_empty() || !asked.contains(&key) && !err.contains(&key));
}
