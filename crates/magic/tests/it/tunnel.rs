//! `magic tunnel`. The whole way (relay in workerd, app, visitors) is `tests/tunnel/e2e.mjs`.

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

#[test]
fn tunnel_end_to_end() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ready = root.join("node_modules/miniflare").exists()
        && Command::new("node").arg("--version").output().is_ok();
    if !ready {
        assert!(
            std::env::var_os("CI").is_none(),
            "no miniflare: pnpm install"
        );
        eprintln!("skipped: needs node and `pnpm install`");
        return;
    }
    let out = Command::new("node")
        .arg(root.join("tests/tunnel/e2e.mjs"))
        .arg(env!("CARGO_BIN_EXE_magic"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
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
    assert!(err.contains("*-tunnel.example.com"), "{err}");
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
}

/// With an `npm` that installs a `cf` which only writes down what it is asked.
#[test]
fn tunnel_setup_uploads_a_hash_and_adds_one_record() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = tmp.path().join("log");
    let npm = format!(
        r#"#!/bin/sh
mkdir -p node_modules/.bin
cat > node_modules/.bin/cf <<'CF'
#!/bin/sh
echo "$@" >> '{0}'
case "$1 $2" in
  "auth whoami") echo '{{"email":"x"}}' ;;
  "dns records") [ "$3" = list ] && echo '[]' || echo '{{}}' ;;
  "deploy --secrets-file") cat secrets.json cloudflare.config.ts >> '{0}' ;;
esac
CF
chmod +x node_modules/.bin/cf
"#,
        log.display()
    );
    std::fs::write(bin.join("npm"), npm).unwrap();
    std::fs::set_permissions(bin.join("npm"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let w = super::common::World::new();
    let config = w.home().join(".config/magic/tunnel.toml");
    let mut child = Command::new(env!("CARGO_BIN_EXE_magic"))
        .args(["tunnel", "setup", "--domain", "example.invalid", "--yes"])
        .env_clear()
        .env("HOME", w.home())
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("MAGIC_EE_KEY", super::common::KEY)
        .env("MAGIC_EE_NO_KEYRING", "1")
        .env("MAGIC_EE_NO_CACHE", "1")
        .env("MAGIC_EE_NO_TTY", "1")
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if config.exists() || child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // It would wait for an address that never comes.
    let _ = child.kill();
    let err = child.wait_with_output().unwrap().stderr;
    let err = String::from_utf8_lossy(&err);
    let saved = std::fs::read_to_string(&config).unwrap_or_else(|_| panic!("{err}"));
    assert_eq!(saved, "domain = \"example.invalid\"\n");
    let log = std::fs::read_to_string(&log).unwrap();
    assert!(log.contains("\"TOKEN_SHA256\":\""), "{log}");
    assert!(log.contains("const domain = \"example.invalid\""), "{log}");
    let create = log
        .lines()
        .find(|l| l.starts_with("dns records create"))
        .unwrap();
    assert!(create.contains("--zone example.invalid"), "{create}");
    assert!(create.contains(r#""proxied":true"#), "{create}");
    // The token itself is in ee and nowhere else.
    assert!(
        w.home().join(".config/envvars/tunnel.age").exists(),
        "{err}"
    );
    assert!(!log.contains("MAGIC_TUNNEL_TOKEN") && !err.contains("MAGIC_TUNNEL_TOKEN="));
}
