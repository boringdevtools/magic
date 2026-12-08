//! Shared harness: a throwaway HOME with the `magic` binary run as `ee`.
#![allow(dead_code)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

/// Test key: bytes `[7; 32]`, id `f2766e98`.
pub const KEY: &str = "EEK1A4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DUXMDP";
pub const KEY_ID: &str = "f2766e98";
/// Second key: bytes `[9; 32]`, id `a1363aad`.
pub const KEY2: &str = "EEK1BEEQSCIJBEEQSCIJBEEQSCIJBEEQSCIJBEEQSCIJBEEQSCIJBEEYYDGB";
pub const KEY2_ID: &str = "a1363aad";
pub const MARKER: &str = "EE_TEST_PLAINTEXT_MARKER";

pub struct World {
    pub tmp: TempDir,
}

impl World {
    pub fn new() -> World {
        let w = World {
            tmp: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(w.home()).unwrap();
        fs::create_dir_all(w.runtime()).unwrap();
        fs::set_permissions(w.runtime(), fs::Permissions::from_mode(0o700)).unwrap();
        w.write_key_file("key", KEY);
        w
    }

    pub fn home(&self) -> PathBuf {
        self.tmp.path().join("home")
    }

    pub fn store(&self) -> PathBuf {
        self.home().join(".config/envvars")
    }

    /// `XDG_DATA_HOME`; ee keeps its state in `<data>/magic/ee`.
    pub fn data(&self) -> PathBuf {
        self.home().join(".local/share")
    }

    pub fn runtime(&self) -> PathBuf {
        self.tmp.path().join("run")
    }

    /// The key file holding the test key (mode 0600).
    pub fn key_file(&self) -> PathBuf {
        self.tmp.path().join("key")
    }

    /// A 0600 key file `name` in the world holding `text`.
    pub fn write_key_file(&self, name: &str, text: &str) -> PathBuf {
        let p = self.tmp.path().join(name);
        fs::write(&p, format!("{text}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        p
    }

    /// `magic env <args>` in a clean environment.
    pub fn ee(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.arg("env")
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.home())
            .env("XDG_DATA_HOME", self.data())
            .env("XDG_RUNTIME_DIR", self.runtime())
            .env("MAGIC_EE_KEY_FILE", self.key_file())
            .env("MAGIC_EE_NO_KEYRING", "1")
            .env("MAGIC_EE_NO_CACHE", "1")
            .env("MAGIC_EE_NO_TTY", "1")
            .env("MAGIC_EE_WRAP", "2")
            .stdin(Stdio::null());
        c
    }

    /// Creates the encrypted file `name` through `ee new <name> --from -`.
    pub fn seed(&self, name: &str, content: &[u8]) {
        let mut child = self
            .ee(&["new", name, "--from", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(content).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "seed {name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A plain (unencrypted) file in the store.
    pub fn plain(&self, name: &str, content: &str) -> PathBuf {
        fs::create_dir_all(self.store()).unwrap();
        let p = self.store().join(name);
        fs::write(&p, content).unwrap();
        p
    }

    /// Fails when the marker sits in any file below the world.
    pub fn assert_no_marker(&self) {
        fn walk(dir: &Path, hits: &mut Vec<PathBuf>) {
            let Ok(rd) = fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                match e.file_type() {
                    Ok(t) if t.is_dir() => walk(&p, hits),
                    Ok(t) if t.is_file() => {
                        if let Ok(b) = fs::read(&p)
                            && b.windows(MARKER.len()).any(|w| w == MARKER.as_bytes())
                        {
                            hits.push(p);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut hits = vec![];
        walk(self.tmp.path(), &mut hits);
        assert!(hits.is_empty(), "plaintext marker found in {hits:?}");
    }
}

pub fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

pub fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}
