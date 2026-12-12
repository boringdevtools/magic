//! Installed plugins: the lock file (`<data>/magic/palette/lock.toml`, written by `magic palette
//! plugin install|update`), discovery of enabled plugins and the sha256 re-check at start.
//!
//! Lock format (schema 1), one table per installed plugin keyed `<name>@<market>`:
//!
//! ```toml
//! schema = 1
//! [plugin."kaihuman@default"]
//! url = "https://github.com/boringdevtools/magic"
//! commit = "<40 hex>"
//! sha256 = "<64 hex>"   # host::hash::dir_sha256 of the installed dir
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::engine::state::GlobalAction;
use crate::manifest::{self, Manifest};
use crate::paths::Paths;
use crate::proto::{Badge, Item, Tone};

pub const LOCK_SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockEntry {
    pub url: String,
    pub commit: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    pub schema: u32,
    #[serde(default)]
    pub plugin: BTreeMap<String, LockEntry>,
    /// Added marketplaces by name: url, ref and the commit they were added at (O7).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub market: BTreeMap<String, MarketLock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketLock {
    pub url: String,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    pub commit: String,
}

impl Default for Lock {
    fn default() -> Lock {
        Lock {
            schema: LOCK_SCHEMA,
            plugin: BTreeMap::new(),
            market: BTreeMap::new(),
        }
    }
}

pub fn lock_key(name: &str, market: &str) -> String {
    format!("{name}@{market}")
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A plugin or market name used as a path component: `[a-z0-9_-]{1,64}`.
pub fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Parse and validate a lock file.
pub fn parse_lock(text: &str) -> Result<Lock, String> {
    let l: Lock = toml::from_str(text).map_err(|e| format!("lock.toml: {e}"))?;
    if l.schema != LOCK_SCHEMA {
        return Err(format!("lock.toml: schema {} is not supported", l.schema));
    }
    for (k, e) in &l.plugin {
        if k.split_once('@')
            .is_none_or(|(n, m)| !safe_name(n) || !safe_name(m))
        {
            return Err(format!("lock.toml: bad key {k:?} (want name@market)"));
        }
        if !hex(&e.commit, 40) {
            return Err(format!("lock.toml: {k}: commit is not 40 hex"));
        }
        if !hex(&e.sha256, 64) {
            return Err(format!("lock.toml: {k}: sha256 is not 64 hex"));
        }
    }
    for (k, e) in &l.market {
        if !safe_name(k) {
            return Err(format!("lock.toml: bad market name {k:?}"));
        }
        if !hex(&e.commit, 40) {
            return Err(format!("lock.toml: market {k}: commit is not 40 hex"));
        }
    }
    Ok(l)
}

pub fn lock_to_string(l: &Lock) -> String {
    toml::to_string(l).unwrap_or_default()
}

/// The lock file, or an empty lock when it does not exist.
pub fn read_lock(paths: &Paths) -> Result<Lock, String> {
    match fs::read_to_string(paths.lock_file()) {
        Ok(t) => parse_lock(&t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Lock::default()),
        Err(e) => Err(format!("{}: {e}", paths.lock_file().display())),
    }
}

/// The global actions of a manifest (`[[action]]`): each targets its `mode` (O10) or else the
/// plugin's first mode, as `<plugin>.<mode>`. An action naming an unknown mode is skipped (lint
/// reports it).
pub fn global_actions(m: &Manifest) -> Vec<GlobalAction> {
    m.actions
        .iter()
        .filter_map(|a| {
            let md = match &a.mode {
                Some(id) => m.modes.iter().find(|x| &x.id == id)?,
                None => m.modes.first()?,
            };
            Some(GlobalAction {
                mode: format!("{}.{}", m.name, md.id),
                id: a.id.clone(),
                title: a.title.clone(),
                subtitle: None,
            })
        })
        .collect()
}

/// One installed plugin found through the lock.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub name: String,
    pub market: String,
    pub dir: PathBuf,
    pub lock: LockEntry,
}

/// Every installed plugin, in lock order (`name@market`).
pub fn installed(paths: &Paths) -> Result<Vec<Installed>, String> {
    let lock = read_lock(paths)?;
    Ok(lock
        .plugin
        .into_iter()
        .filter_map(|(k, e)| {
            let (n, m) = k.split_once('@')?;
            Some(Installed {
                name: n.to_string(),
                market: m.to_string(),
                dir: paths.plugin_install(m, n),
                lock: e,
            })
        })
        .collect())
}

/// Read and lint `<dir>/plugin.toml`; lint errors are joined into one message.
pub fn load_manifest(dir: &Path) -> Result<Manifest, String> {
    let p = dir.join("plugin.toml");
    let text = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    manifest::load(&text).map(|(m, _)| m).map_err(|issues| {
        issues
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    })
}

/// Why a plugin may not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    /// The files differ from the lock (exit 4 in the CLI).
    Changed {
        name: String,
    },
    Broken {
        name: String,
        msg: String,
    },
}

impl StartError {
    pub fn message(&self) -> String {
        match self {
            StartError::Changed { name } => {
                format!("plugin {name}: files changed, run `magic palette plugin update`")
            }
            StartError::Broken { name, msg } => format!("plugin {name}: {msg}"),
        }
    }

    /// The row shown instead of the plugin's answers.
    pub fn item(&self) -> Item {
        let name = match self {
            StartError::Changed { name } | StartError::Broken { name, .. } => name,
        };
        Item {
            badge: Some(Badge {
                text: "plugin".into(),
                tone: Tone::Bad,
            }),
            ..Item::new(format!("plugin-error:{name}"), self.message())
        }
    }
}

/// The sha256 re-check done before every start.
pub fn verify(inst: &Installed) -> Result<(), StartError> {
    match super::hash::dir_sha256(&inst.dir) {
        Ok(h) if h == inst.lock.sha256 => Ok(()),
        Ok(_) => Err(StartError::Changed {
            name: inst.name.clone(),
        }),
        Err(e) => Err(StartError::Broken {
            name: inst.name.clone(),
            msg: e,
        }),
    }
}

/// An enabled plugin, ready for the host.
#[derive(Debug, Clone, PartialEq)]
pub struct Enabled {
    pub inst: Installed,
    pub manifest: Manifest,
}

/// The installed plugins named in `enabled` (`palette.toml [plugins] enabled`, plain names or
/// `name@market`). A plugin installed from several markets without `@market` = the first in
/// lock order. Names not installed or with a broken manifest come back as errors (one row each).
pub fn enabled(paths: &Paths, enabled: &[String]) -> (Vec<Enabled>, Vec<StartError>) {
    let all = match installed(paths) {
        Ok(a) => a,
        Err(e) => {
            return (
                Vec::new(),
                vec![StartError::Broken {
                    name: "lock".into(),
                    msg: e,
                }],
            );
        }
    };
    let mut ok = Vec::new();
    let mut bad = Vec::new();
    for want in enabled {
        let (n, m) = match want.split_once('@') {
            Some((n, m)) => (n, Some(m)),
            None => (want.as_str(), None),
        };
        let Some(inst) = all
            .iter()
            .find(|i| i.name == n && m.is_none_or(|m| m == i.market))
        else {
            bad.push(StartError::Broken {
                name: n.to_string(),
                msg: "enabled but not installed".into(),
            });
            continue;
        };
        match load_manifest(&inst.dir) {
            Ok(manifest) if manifest.name == inst.name => ok.push(Enabled {
                inst: inst.clone(),
                manifest,
            }),
            Ok(manifest) => bad.push(StartError::Broken {
                name: n.to_string(),
                msg: format!("manifest name is {:?}", manifest.name),
            }),
            Err(msg) => bad.push(StartError::Broken {
                name: n.to_string(),
                msg,
            }),
        }
    }
    (ok, bad)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Env;

    const C40: &str = "0123456789abcdef0123456789abcdef01234567";

    fn paths(d: &Path) -> Paths {
        Paths::from(&Env {
            home: Some(d.to_string_lossy().into_owned()),
            ..Env::default()
        })
    }

    fn install(p: &Paths, name: &str, market: &str, manifest: &str) -> LockEntry {
        let dir = p.plugin_install(market, name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("plugin.toml"), manifest).unwrap();
        LockEntry {
            url: "https://example.com/x".into(),
            commit: C40.into(),
            sha256: super::super::hash::dir_sha256(&dir).unwrap(),
        }
    }

    fn manifest(name: &str) -> String {
        format!(
            "schema = 1\nprotocol = 1\nname = \"{name}\"\nversion = \"0.1.0\"\nsummary = \"s\"\n\
             runtime = \"declarative\"\n[[mode]]\nid = \"x\"\nprefix = \"zq\"\ntitle = \"X\"\n\
             [[mode.item]]\ntitle = \"t\"\ncopy = \"c\"\n"
        )
    }

    #[test]
    fn global_action_targets_named_mode() {
        let text = "schema = 1\nprotocol = 1\nname = \"p\"\nversion = \"1\"\nsummary = \"s\"\n\
            runtime = \"bundled\"\n\
            [[mode]]\nid = \"a\"\nprefix = \"pa\"\ntitle = \"A\"\n\
            [[mode]]\nid = \"b\"\nprefix = \"pb\"\ntitle = \"B\"\n\
            [[action]]\nid = \"x\"\ntitle = \"X\"\n\
            [[action]]\nid = \"y\"\ntitle = \"Y\"\nmode = \"b\"\n";
        let (m, _) = crate::manifest::load(text).unwrap();
        let g = global_actions(&m);
        assert_eq!(
            g.iter()
                .map(|a| (a.id.as_str(), a.mode.as_str()))
                .collect::<Vec<_>>(),
            [("x", "p.a"), ("y", "p.b")]
        );
        let bad = text.replace("mode = \"b\"", "mode = \"zz\"");
        let err = crate::manifest::load(&bad).expect_err("lint error");
        assert!(
            err.iter().any(|i| i.to_string().contains("action[1].mode")),
            "{err:?}"
        );
    }

    #[test]
    fn lock_roundtrip_and_validation() {
        let mut l = Lock::default();
        l.plugin.insert(
            lock_key("kaihuman", "default"),
            LockEntry {
                url: "u".into(),
                commit: C40.into(),
                sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            },
        );
        let t = lock_to_string(&l);
        assert!(t.contains("[plugin.\"kaihuman@default\"]"), "{t}");
        assert_eq!(parse_lock(&t).unwrap(), l);
        assert!(parse_lock(&t.replace(C40, "abc")).is_err());
        assert!(parse_lock(&t.replace("kaihuman@default", "kaihuman")).is_err());
        assert!(parse_lock(&t.replace("kaihuman@default", "x@../..")).is_err());
        assert!(parse_lock("schema = 2").is_err());
        assert!(parse_lock("schema = 1\nextra = 1").is_err());
    }

    #[test]
    fn enabled_and_verify() {
        let d = tempfile::tempdir().unwrap();
        let p = paths(d.path());
        let mut l = Lock::default();
        l.plugin.insert(
            lock_key("good", "m1"),
            install(&p, "good", "m1", &manifest("good")),
        );
        l.plugin.insert(
            lock_key("liar", "m1"),
            install(&p, "liar", "m1", &manifest("other")),
        );
        fs::create_dir_all(p.lock_file().parent().unwrap()).unwrap();
        fs::write(p.lock_file(), lock_to_string(&l)).unwrap();

        let (ok, bad) = enabled(
            &p,
            &[
                "good".into(),
                "liar".into(),
                "missing".into(),
                "good@m2".into(),
            ],
        );
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].manifest.name, "good");
        assert_eq!(bad.len(), 3, "{bad:?}");
        assert!(bad[1].message().contains("not installed"));

        assert_eq!(verify(&ok[0].inst), Ok(()));
        fs::write(ok[0].inst.dir.join("extra"), "x").unwrap();
        let e = verify(&ok[0].inst).unwrap_err();
        assert_eq!(
            e.message(),
            "plugin good: files changed, run `magic palette plugin update`"
        );
        assert_eq!(e.item().badge.unwrap().tone, Tone::Bad);
    }
}
