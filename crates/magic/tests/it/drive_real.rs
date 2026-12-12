//! `magic drive` with the real rclone (>= 1.76.0) on local dirs: two "machines" A and B (own
//! HOME, ee store, state and config) share one local dir as the remote behind the env-defined
//! crypt. Skipped with a printed line when rclone is absent or older (plan D12).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::common::{World, code, err, out};

/// `Some(reason)` when the real set cannot run here.
fn skip_reason() -> Option<String> {
    let o = match Command::new("rclone").arg("version").output() {
        Ok(o) => o,
        Err(_) => return Some("rclone not found".into()),
    };
    let s = String::from_utf8_lossy(&o.stdout);
    let line = s.lines().next().unwrap_or("").trim().to_string();
    let num: String = line
        .strip_prefix("rclone v")
        .unwrap_or("")
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let v: Vec<u32> = num.split('.').filter_map(|p| p.parse().ok()).collect();
    if v.len() == 3 && (v[0], v[1], v[2]) >= (1, 76, 0) {
        None
    } else {
        Some(format!("{line:?} is below 1.76.0"))
    }
}

struct M {
    w: World,
    host: &'static str,
    remote_root: PathBuf,
}

impl M {
    fn new(host: &'static str, remote_root: &Path) -> M {
        let m = M {
            w: World::new(),
            host,
            remote_root: remote_root.to_path_buf(),
        };
        fs::create_dir_all(m.local()).unwrap();
        m
    }

    fn t(&self) -> &Path {
        self.w.tmp.path()
    }

    fn local(&self) -> PathBuf {
        self.t().join("local")
    }

    fn trash(&self) -> PathBuf {
        self.w.data().join("magic/drive/docs/trash")
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.arg("drive")
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.w.home())
            .env("XDG_CONFIG_HOME", self.t().join("config"))
            .env("XDG_STATE_HOME", self.t().join("state"))
            .env("XDG_DATA_HOME", self.w.data())
            .env("XDG_CACHE_HOME", self.t().join("cache"))
            .env("XDG_RUNTIME_DIR", self.w.runtime())
            .env("MAGIC_EE_KEY_FILE", self.w.key_file())
            .env("MAGIC_EE_NO_KEYRING", "1")
            .env("MAGIC_EE_NO_CACHE", "1")
            .env("MAGIC_EE_NO_TTY", "1")
            .env("RCLONE_CONFIG", self.t().join("rclone.conf"))
            .env("RCLONE_CONFIG_BASE_TYPE", "local")
            .stdin(Stdio::null());
        c
    }

    fn ok(&self, args: &[&str]) -> Output {
        let o = self.cmd(args).output().unwrap();
        assert_eq!(code(&o), 0, "{} {args:?}: {}", self.host, err(&o));
        o
    }

    fn init(&self) {
        let local = self.local();
        let remote = format!("base:{}", self.remote_root.display());
        self.ok(&[
            "init",
            "docs",
            local.to_str().unwrap(),
            &remote,
            "--host",
            self.host,
        ]);
    }

    fn once(&self) {
        self.ok(&["once", "docs"]);
    }

    fn import(&self, export: &str) {
        let pw = |p: &str| {
            export
                .lines()
                .find_map(|l| l.strip_prefix(p))
                .unwrap()
                .to_string()
        };
        let text = format!(
            "password={}\npassword2={}\n",
            pw("# plain password: "),
            pw("# plain password2: ")
        );
        let mut child = self
            .cmd(&["key", "import", "docs"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        let o = child.wait_with_output().unwrap();
        assert_eq!(code(&o), 0, "{}", err(&o));
    }
}

fn files(root: &Path) -> Vec<String> {
    fn walk(d: &Path, root: &Path, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            out.push(p.strip_prefix(root).unwrap().to_string_lossy().into_owned());
            if p.is_dir() {
                walk(&p, root, out);
            }
        }
    }
    let mut v = vec![];
    walk(root, root, &mut v);
    v.sort();
    v
}

#[test]
fn two_machines_over_crypt() {
    if let Some(why) = skip_reason() {
        println!("drive_real: skipped: {why}");
        return;
    }
    let shared = tempfile::tempdir().unwrap();
    let remote = shared.path().join("remote");
    fs::create_dir_all(&remote).unwrap();
    let a = M::new("a", &remote);
    let b = M::new("b", &remote);

    // init push from A.
    fs::write(a.local().join("one.txt"), "one").unwrap();
    a.init();
    let export = out(&a.ok(&["key", "export", "docs", "--yes"]));

    // init pull on B with A's key.
    b.import(&export);
    b.init();
    assert_eq!(
        fs::read_to_string(b.local().join("one.txt")).unwrap(),
        "one"
    );

    // An edit on A reaches B.
    fs::write(a.local().join("one.txt"), "one, edited on a").unwrap();
    a.once();
    b.once();
    assert_eq!(
        fs::read_to_string(b.local().join("one.txt")).unwrap(),
        "one, edited on a"
    );

    // A delete on A lands in B's local trash.
    fs::write(a.local().join("two.txt"), "two").unwrap();
    a.once();
    b.once();
    assert!(b.local().join("two.txt").is_file());
    fs::remove_file(a.local().join("two.txt")).unwrap();
    a.once();
    b.once();
    assert!(!b.local().join("two.txt").exists());
    let trash = files(&b.trash());
    assert!(
        trash.iter().any(|f| f.ends_with("/two.txt")),
        "B trash: {trash:?}"
    );

    // Both sides edit the same file: two files remain.
    fs::write(a.local().join("three.txt"), "three").unwrap();
    a.once();
    b.once();
    fs::write(a.local().join("three.txt"), "three from a").unwrap();
    fs::write(b.local().join("three.txt"), "three from b, longer").unwrap();
    a.once();
    b.once();
    let threes: Vec<String> = files(&b.local())
        .into_iter()
        .filter(|f| f.contains("three"))
        .collect();
    assert_eq!(threes.len(), 2, "{threes:?}");
    assert!(threes.iter().any(|f| f.contains("conflict")), "{threes:?}");

    // The remote holds no plaintext name (encrypted base32 names never contain a dot).
    for f in files(&remote) {
        for plain in [".txt", ".magic-drive"] {
            assert!(!f.contains(plain), "plaintext name in remote: {f}");
        }
    }
}
