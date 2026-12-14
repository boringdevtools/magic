//! Runs the real `kh` binary in a temp home against the fake GitHub (`Kh::new`) or a temp
//! local folder (`kh.local()`). Never touches the real keyring (`KH_TEST_SECRETS`).

#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::fake_github::FakeGithub;

pub const REPO: &str = "me/notes";
pub const TOKEN: &str = "tok";

pub struct Kh {
    pub home: tempfile::TempDir,
    pub gh: FakeGithub,
    /// Extra env for every run (`KH_NOW`, `KH_DIR`, …).
    pub env: Vec<(String, String)>,
    /// `KAIHUMAN_GITHUB_TOKEN` (None: only the secrets file).
    pub token: Option<String>,
    pub cwd: Option<PathBuf>,
}

#[derive(Debug)]
pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    /// stdout as JSON lines.
    pub fn lines(&self) -> Vec<serde_json::Value> {
        self.stdout
            .lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
            .collect()
    }

    pub fn json(&self) -> serde_json::Value {
        let l = self.lines();
        assert_eq!(l.len(), 1, "one object expected: {self:?}");
        l.into_iter().next().unwrap()
    }

    /// The `{"error":{…}}` object on stderr.
    pub fn error(&self) -> serde_json::Value {
        serde_json::from_str(self.stderr.trim()).unwrap_or_else(|e| panic!("{e}: {self:?}"))
    }

    pub fn ok(self) -> Self {
        assert_eq!(self.code, 0, "{self:?}");
        self
    }
}

impl Kh {
    /// Fake GitHub with `REPO`/`TOKEN`, palette.json pointing at it.
    pub fn new() -> Self {
        let kh = Kh {
            home: tempfile::tempdir().unwrap(),
            gh: FakeGithub::start(REPO, TOKEN),
            env: vec![],
            token: Some(TOKEN.into()),
            cwd: None,
        };
        kh.write_settings(&format!(r#"{{"repo":"{REPO}","repos":["{REPO}"]}}"#));
        kh
    }

    /// No palette.json repository.
    pub fn bare() -> Self {
        let kh = Self::new();
        let _ = std::fs::remove_file(kh.settings_file());
        kh
    }

    pub fn settings_file(&self) -> PathBuf {
        self.home.path().join("config/kaihuman/palette.json")
    }

    pub fn write_settings(&self, json: &str) {
        let f = self.settings_file();
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, json).unwrap();
    }

    pub fn secrets_file(&self) -> PathBuf {
        self.home.path().join("secrets.json")
    }

    /// A local work tree `<home>/clone` with `.git/` and `.kh/`; returns its path.
    pub fn local(&self) -> PathBuf {
        let d = self.home.path().join("clone");
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::create_dir_all(d.join(".kh")).unwrap();
        d
    }

    pub fn set(&mut self, k: &str, v: &str) -> &mut Self {
        self.env.push((k.into(), v.into()));
        self
    }

    pub fn run(&self, args: &[&str]) -> Run {
        self.run_stdin(args, None)
    }

    pub fn run_stdin(&self, args: &[&str], stdin: Option<&str>) -> Run {
        let h = self.home.path();
        let mut c = Command::new(env!("CARGO_BIN_EXE_kh"));
        c.args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", h)
            .env("XDG_CONFIG_HOME", h.join("config"))
            .env("XDG_DATA_HOME", h.join("data"))
            .env("XDG_CACHE_HOME", h.join("cache"))
            .env("XDG_STATE_HOME", h.join("state"))
            .env("KAIHUMAN_GITHUB_API", self.gh.api())
            .env("KH_TEST_SECRETS", self.secrets_file())
            .current_dir(self.cwd.as_deref().unwrap_or(h))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(t) = &self.token {
            c.env("KAIHUMAN_GITHUB_TOKEN", t);
        }
        for (k, v) in &self.env {
            c.env(k, v);
        }
        let mut child = c.spawn().unwrap();
        {
            let mut i = child.stdin.take().unwrap();
            if let Some(s) = stdin {
                i.write_all(s.as_bytes()).unwrap();
            }
        }
        let o = child.wait_with_output().unwrap();
        Run {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }
}

pub fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}
