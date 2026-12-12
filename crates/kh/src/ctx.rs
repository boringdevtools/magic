//! Per-run context, frozen after T0: global flags, environment, output, store choice, token,
//! confirmation, clock. Commands get `&Ctx` and never read the process environment themselves.

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use palette_kaihuman::auth::token::{self, SecretStore};
use palette_kaihuman::config::{Env, Settings, is_repo_name};
use palette_kaihuman::error::KhError;
use palette_kaihuman::gh::client::Client;
use palette_kaihuman::ops;
use palette_kaihuman::store::gh::GhStore;
use palette_kaihuman::store::local::LocalStore;
use palette_kaihuman::store::{DryRun, Store};

use crate::cli::Global;
use crate::out::Out;

/// Which store a run uses, and why (`kh status`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backend {
    Local { dir: PathBuf, source: &'static str },
    Github { repo: String, source: &'static str },
}

impl Backend {
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Backend::Local { dir, source } => serde_json::json!({
                "backend": "local", "dir": dir.display().to_string(), "source": source,
            }),
            Backend::Github { repo, source } => serde_json::json!({
                "backend": "github", "repo": repo, "source": source,
            }),
        }
    }
}

/// Variable lookup (the process, or a test's map).
type VarFn = Box<dyn Fn(&str) -> Option<String>>;

pub struct Ctx {
    pub g: Global,
    pub env: Env,
    pub out: Out,
    pub cwd: PathBuf,
    vars: VarFn,
    stdin_tty: bool,
    dry: Mutex<Option<Arc<DryRun>>>,
}

#[allow(dead_code, reason = "seams the wave-1 noun lanes use")]
impl Ctx {
    /// From the process (main).
    pub fn from_os(g: Global) -> Self {
        let out = Out::new(
            g.json,
            g.plain,
            g.quiet,
            std::io::stdout().is_terminal(),
            std::io::stderr().is_terminal(),
        );
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Ctx {
            env: Env::from_vars(&var),
            out,
            cwd: std::env::current_dir().unwrap_or_default(),
            vars: Box::new(var),
            stdin_tty: std::io::stdin().is_terminal(),
            dry: Mutex::new(None),
            g,
        }
    }

    pub fn var(&self, k: &str) -> Option<String> {
        (self.vars)(k)
    }

    /// `--commit` or `KH_COMMIT=1` (local backend: also `git commit`).
    pub fn git_commit(&self) -> bool {
        self.g.commit || self.var("KH_COMMIT").as_deref() == Some("1")
    }

    /// First match: `--dir` or `--repo` (both = usage error), `KH_DIR`, `KH_REPO`, cwd in a work tree with `.kh/`,
    /// palette.json's current repository. None: usage error.
    pub fn backend(&self) -> Result<Backend, KhError> {
        let local = |d: String, source| {
            let dir = self.cwd.join(d);
            if !dir.is_dir() {
                return Err(KhError::Usage(format!("{}: no such folder", dir.display())));
            }
            Ok(Backend::Local { dir, source })
        };
        let github = |repo: String, source| {
            if !is_repo_name(&repo) {
                return Err(KhError::Usage(format!(
                    "{repo}: not an owner/name repository"
                )));
            }
            Ok(Backend::Github { repo, source })
        };
        match (self.g.dir.clone(), self.g.repo.clone()) {
            (Some(_), Some(_)) => {
                return Err(KhError::Usage("--dir and --repo exclude each other".into()));
            }
            (Some(d), None) => return local(d, "--dir"),
            (None, Some(r)) => return github(r, "--repo"),
            (None, None) => {}
        }
        if let Some(d) = self.var("KH_DIR") {
            return local(d, "KH_DIR");
        }
        if let Some(r) = self.var("KH_REPO") {
            return github(r, "KH_REPO");
        }
        if let Some(dir) = LocalStore::discover(&self.cwd) {
            return Ok(Backend::Local { dir, source: "cwd" });
        }
        if let Some(r) = Settings::load(&self.env).repo() {
            return github(r, "palette.json");
        }
        Err(KhError::Usage(
            "no repository: pass --repo owner/name or --dir <clone>, or run `kh repo use owner/name`"
                .into(),
        ))
    }

    /// The keyring, or the JSON file `KH_TEST_SECRETS` names (tests only).
    pub fn secrets(&self) -> Box<dyn SecretStore> {
        match self.var("KH_TEST_SECRETS") {
            Some(p) => Box::new(FileSecrets(PathBuf::from(p))),
            None => token::os_store(),
        }
    }

    /// `KAIHUMAN_GITHUB_TOKEN`, else the keyring; none = `Auth`.
    pub fn token(&self) -> Result<String, KhError> {
        token::token(self.env.token.as_deref(), self.secrets().as_ref()).map_err(KhError::Auth)
    }

    pub fn client(&self, repo: &str) -> Result<Client, KhError> {
        Ok(Client::new(&self.env.api, &self.token()?, repo))
    }

    /// The store of [`backend`](Self::backend), wrapped for `--dry-run` (one `DryRun` per run,
    /// so a second call keeps the first's changes). A dry run's reads never see its own
    /// held-back writes: an op that writes and then re-reads previews from the old content.
    pub fn store(&self) -> Result<Arc<dyn Store>, KhError> {
        if let Some(d) = self.dry.lock().ok().and_then(|d| d.clone()) {
            return Ok(d);
        }
        let inner: Box<dyn Store> = match self.backend()? {
            Backend::Local { dir, .. } => Box::new(LocalStore::new(dir, self.git_commit())),
            Backend::Github { repo, .. } => Box::new(GhStore::new(self.client(&repo)?)),
        };
        if !self.g.dry_run {
            return Ok(Arc::from(inner));
        }
        let dry = Arc::new(DryRun::new(inner));
        if let Ok(mut d) = self.dry.lock() {
            *d = Some(dry.clone());
        }
        Ok(dry)
    }

    /// The changes a `--dry-run` held back (main prints them after the command).
    pub fn dry_run_changes(&self) -> Vec<palette_kaihuman::store::Change> {
        self.dry
            .lock()
            .ok()
            .and_then(|d| d.as_ref().map(|d| d.changes()))
            .unwrap_or_default()
    }

    /// Now: `KH_NOW` (RFC 3339 / jiff zoned string, tests) or the system clock and zone.
    pub fn now(&self) -> Result<jiff::Zoned, KhError> {
        match self.var("KH_NOW") {
            None => Ok(jiff::Zoned::now()),
            Some(s) => {
                let now = s
                    .parse::<jiff::Zoned>()
                    .or_else(|_| {
                        s.parse::<jiff::Timestamp>()
                            .map(|t| t.to_zoned(jiff::tz::TimeZone::UTC))
                    })
                    .map_err(|e| KhError::Usage(format!("KH_NOW={s}: {e}")))?;
                // a fixed clock brings its zone: due presets and log stamps follow it
                palette_kaihuman::formats::dates::set_zone(Some(now.time_zone().clone()));
                Ok(now)
            }
        }
    }

    /// The ops context over `store`.
    pub fn op<'a>(&self, store: &'a dyn Store) -> Result<ops::Ctx<'a>, KhError> {
        let mut cx = ops::Ctx::new(store, self.now()?);
        cx.message = self.g.message.clone();
        Ok(cx)
    }

    /// Destructive step: `--yes` passes; a tty asks `y/N` on stderr; else a usage error.
    pub fn confirm(&self, what: &str) -> Result<(), KhError> {
        if self.g.yes || self.g.dry_run {
            return Ok(());
        }
        if !self.stdin_tty {
            return Err(KhError::Usage(format!("{what}: pass --yes to confirm")));
        }
        let mut err = std::io::stderr().lock();
        let _ = write!(err, "{what}? [y/N] ");
        let _ = err.flush();
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        match line.trim() {
            "y" | "Y" | "yes" => Ok(()),
            _ => Err(KhError::Usage("cancelled".into())),
        }
    }

    /// Whether stdin is a terminal (commands that read `--stdin` input check it).
    pub fn stdin_is_tty(&self) -> bool {
        self.stdin_tty
    }
}

/// `KH_TEST_SECRETS`: a JSON object `{"service/user": secret}` (tests; never the real keyring).
struct FileSecrets(PathBuf);

impl FileSecrets {
    fn load(&self) -> serde_json::Map<String, serde_json::Value> {
        std::fs::read_to_string(&self.0)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save(&self, m: &serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
        let text = serde_json::Value::Object(m.clone()).to_string();
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(&self.0)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .map_err(|e| e.to_string())
    }
}

impl SecretStore for FileSecrets {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>, String> {
        Ok(self
            .load()
            .get(&format!("{service}/{user}"))
            .and_then(|v| v.as_str())
            .map(str::to_string))
    }
    fn set(&self, service: &str, user: &str, secret: &str) -> Result<(), String> {
        let mut m = self.load();
        m.insert(format!("{service}/{user}"), secret.into());
        self.save(&m)
    }
    fn delete(&self, service: &str, user: &str) -> Result<(), String> {
        let mut m = self.load();
        m.remove(&format!("{service}/{user}"));
        self.save(&m)
    }
}
