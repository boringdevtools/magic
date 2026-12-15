//! Plugin host: child processes, declarative plugins, registry, sha256 checks.
//!
//! Owner: T3.1 (docs/plans/palette-3-plan.md). Module list frozen after M0.
//!
//! [`Host::build`] turns the enabled plugins into [`Mode`]s the engine treats like built-ins:
//! declarative ones answer in-process, `exec` / `bundled` ones through a [`child::Plugin`]
//! supervisor (lazy start, sha256 re-check before every start). Answers not tied to a request
//! (`ready.contribute`, effects outside a request, `editor`) arrive on the `events` channel with
//! `mode` = plugin name; the daemon answers effects with [`Host::send`] (`effect_result`).

pub mod child;
pub mod declarative;
pub mod hash;
pub mod registry;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;

use crate::manifest::{Manifest, Runtime};
use crate::modes::{ActionReq, Answer, Mode, ModeMeta, Query, Sink};
use crate::paths::Paths;
use crate::proto::{self, HostMsg};

use self::child::{Config, Plugin, Spawn, Timing};
use self::registry::{Enabled, StartError};

/// Host settings shared by every plugin.
#[derive(Debug, Clone)]
pub struct HostConfig {
    pub paths: Paths,
    /// `magic-palette` for `runtime = "bundled"` (`<exe> --plugin <name>`); `None` = bundled
    /// plugins cannot start (one error row).
    pub bundled_exe: Option<PathBuf>,
    /// `hello.caps`.
    pub caps: Vec<String>,
    pub locale: String,
    pub version: String,
    pub timing: Timing,
    /// Redacted protocol traces in the daemon log (`--debug`).
    pub debug: bool,
}

impl HostConfig {
    pub fn new(paths: Paths) -> HostConfig {
        HostConfig {
            paths,
            bundled_exe: None,
            caps: proto::CAPS.iter().map(|c| (*c).to_string()).collect(),
            locale: std::env::var("LANG")
                .ok()
                .and_then(|l| l.split(['.', '@']).next().map(String::from))
                .filter(|l| !l.is_empty() && l != "C" && l != "POSIX")
                .unwrap_or_else(|| "en".into()),
            version: env!("CARGO_PKG_VERSION").into(),
            timing: Timing::default(),
            debug: false,
        }
    }
}

/// The argv a non-declarative plugin starts with. `Err` = cannot start (shown as one row).
pub fn spawn_spec(
    m: &Manifest,
    dir: &std::path::Path,
    bundled: Option<&std::path::Path>,
) -> Result<Spawn, String> {
    let argv = match m.runtime {
        Runtime::Declarative => return Err("declarative plugins have no process".into()),
        Runtime::Bundled => match bundled {
            Some(exe) => vec![
                exe.to_string_lossy().into_owned(),
                "--plugin".into(),
                m.name.clone(),
            ],
            None => return Err("bundled plugins need magic-palette".into()),
        },
        Runtime::Exec => {
            let Some((a0, rest)) = m.exec.split_first() else {
                return Err("exec is empty".into());
            };
            if let Some(p) = crate::manifest::argv0_problem(a0) {
                return Err(format!("exec[0]: {p}"));
            }
            let a0 = if crate::manifest::INTERPRETERS.contains(&a0.as_str()) {
                a0.clone()
            } else {
                dir.join(a0.strip_prefix("./").unwrap_or(a0))
                    .to_string_lossy()
                    .into_owned()
            };
            std::iter::once(a0).chain(rest.iter().cloned()).collect()
        }
    };
    Ok(Spawn {
        argv,
        cwd: dir.to_path_buf(),
        env: vec![("MAGIC_PALETTE_PLUGIN".into(), m.name.clone())],
    })
}

/// A plugin mode backed by a child process.
pub struct ChildMode {
    meta: ModeMeta,
    /// The manifest id (without `<plugin>.`), as sent in `query.mode`.
    local: String,
    plugin: Plugin,
}

impl Mode for ChildMode {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        self.plugin.request(
            HostMsg::Query {
                id: q.id,
                mode: self.local.clone(),
                text: q.text.clone(),
                submit: q.submit,
                main: q.main,
            },
            sink,
        );
    }

    fn children(&mut self, item: &str, sink: Sink) {
        self.plugin.request(
            HostMsg::Children {
                id: sink.id(),
                item: item.into(),
            },
            sink,
        );
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        self.plugin.request(
            HostMsg::Action {
                id: a.id,
                action: a.action.clone(),
                item: a.item.clone(),
                inputs: a.inputs.clone(),
            },
            sink,
        );
    }

    fn preview(&mut self, item: &str, sink: Sink) {
        self.plugin.request(
            HostMsg::Preview {
                id: sink.id(),
                mode: self.local.clone(),
                item: item.into(),
            },
            sink,
        );
    }
}

/// A mode whose plugin cannot run (not installed, broken manifest): one error row.
pub struct BrokenMode {
    meta: ModeMeta,
    err: StartError,
}

impl Mode for BrokenMode {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, _q: &Query, sink: Sink) {
        sink.items(vec![self.err.item()]);
    }
}

/// The running plugins.
#[derive(Default)]
pub struct Host {
    plugins: BTreeMap<String, Plugin>,
}

impl Host {
    /// Modes for every enabled plugin (declarative in-process, the rest behind a supervisor).
    pub fn build(
        cfg: &HostConfig,
        enabled: Vec<Enabled>,
        events: &Sender<Answer>,
    ) -> (Host, Vec<Box<dyn Mode>>) {
        let mut host = Host::default();
        let mut modes: Vec<Box<dyn Mode>> = Vec::new();
        for e in enabled {
            let m = &e.manifest;
            if m.runtime == Runtime::Declarative {
                modes.extend(declarative::modes(m));
                continue;
            }
            let spawn = match spawn_spec(m, &e.inst.dir, cfg.bundled_exe.as_deref()) {
                Ok(s) => s,
                Err(msg) => {
                    let err = StartError::Broken {
                        name: m.name.clone(),
                        msg,
                    };
                    modes.extend(m.modes.iter().map(|md| {
                        Box::new(BrokenMode {
                            meta: declarative::meta(&m.name, md),
                            err: err.clone(),
                        }) as Box<dyn Mode>
                    }));
                    continue;
                }
            };
            let inst = e.inst.clone();
            let plugin = Plugin::spawn(
                Config {
                    name: m.name.clone(),
                    spawn,
                    hello: HostMsg::Hello {
                        v: proto::VERSION,
                        host: format!("magic-palette/{}", cfg.version),
                        locale: cfg.locale.clone(),
                        dirs: cfg.paths.plugin_dirs(&m.name),
                        caps: cfg.caps.clone(),
                    },
                    background: m.background,
                    idle: (!m.background && m.idle_secs > 0)
                        .then(|| Duration::from_secs(m.idle_secs)),
                    verify: Some(Box::new(move || registry::verify(&inst))),
                    timing: cfg.timing,
                    log: Some(cfg.paths.log_file()),
                    debug: cfg.debug,
                    input: m.permissions.input,
                },
                events.clone(),
            );
            for md in &m.modes {
                modes.push(Box::new(ChildMode {
                    meta: declarative::meta(&m.name, md),
                    local: md.id.clone(),
                    plugin: plugin.clone(),
                }));
            }
            if m.background {
                plugin.start();
            }
            host.plugins.insert(m.name.clone(), plugin);
        }
        (host, modes)
    }

    /// The supervisor of a plugin (`kaihuman`, or a mode id `kaihuman.bookmarks`).
    pub fn plugin(&self, name_or_mode: &str) -> Option<&Plugin> {
        let name = name_or_mode.split('.').next().unwrap_or(name_or_mode);
        self.plugins.get(name)
    }

    /// `editor`, `effect_result`, `event` to one plugin. `false` = no such plugin.
    pub fn send(&self, name_or_mode: &str, msg: HostMsg) -> bool {
        self.plugin(name_or_mode).map(|p| p.send(msg)).is_some()
    }

    /// Start every process plugin now (they start on their first query otherwise); their names.
    /// Each answers `ready` on the events channel (`query --plugins=all` merges `contribute`).
    pub fn start_all(&self) -> Vec<String> {
        self.plugins
            .values()
            .map(|p| {
                p.start();
                p.name().to_string()
            })
            .collect()
    }

    /// `event show|hide` to every running plugin.
    pub fn broadcast(&self, msg: &HostMsg) {
        for p in self.plugins.values() {
            p.send(msg.clone());
        }
    }

    /// Shutdown ladder for every plugin, in parallel.
    pub fn shutdown(&self) {
        std::thread::scope(|s| {
            for p in self.plugins.values() {
                s.spawn(|| p.shutdown());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Env;
    use crate::proto::PluginMsg;
    use registry::{Installed, LockEntry};
    use std::fs;
    use std::sync::mpsc::channel;

    fn enabled(dir: &std::path::Path, manifest: &str) -> Enabled {
        fs::write(dir.join("plugin.toml"), manifest).unwrap();
        let src = format!("{}/tests/bin/fakeplugin", env!("CARGO_MANIFEST_DIR"));
        fs::copy(src, dir.join("fakeplugin")).unwrap();
        let (m, _) = crate::manifest::load(manifest).unwrap();
        Enabled {
            inst: Installed {
                name: m.name.clone(),
                market: "local".into(),
                dir: dir.to_path_buf(),
                lock: LockEntry {
                    url: "u".into(),
                    commit: "0".repeat(40),
                    sha256: hash::dir_sha256(dir).unwrap(),
                },
            },
            manifest: m,
        }
    }

    const EXEC: &str = r#"
schema = 1
protocol = 1
name = "fake"
version = "0.1.0"
summary = "fake"
runtime = "exec"
exec = ["sh", "fakeplugin"]
[[mode]]
id = "things"
prefix = "zt"
title = "Things"
"#;

    #[test]
    fn exec_plugin_end_to_end_and_sha_recheck() {
        let home = tempfile::tempdir().unwrap();
        let pdir = tempfile::tempdir().unwrap();
        let paths = Paths::from(&Env {
            home: Some(home.path().to_string_lossy().into_owned()),
            ..Env::default()
        });
        let mut cfg = HostConfig::new(paths.clone());
        cfg.debug = true;
        let e = enabled(pdir.path(), EXEC);
        let (tx, events) = channel();
        let (host, mut modes) = Host::build(&cfg, vec![e], &tx);
        assert_eq!(modes.len(), 1);
        assert_eq!(modes[0].meta().id, "fake.things");
        let (s, rx) = Sink::pair(1, "fake.things");
        modes[0].query(
            &Query {
                id: 1,
                text: "abc".into(),
                ..Query::default()
            },
            s,
        );
        let a = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(a.mode, "fake.things");
        assert!(matches!(&a.msg, PluginMsg::Items { items, .. } if items[0].title == "abc"));
        let (s, rx) = Sink::pair(2, "fake.things");
        modes[0].action(
            &ActionReq {
                id: 2,
                action: "default".into(),
                item: Some("r".into()),
                ..ActionReq::default()
            },
            s,
        );
        let a = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(&a.msg, PluginMsg::Done { toast: Some(t), .. } if t == "acted"));
        assert!(events.recv_timeout(Duration::from_secs(1)).is_ok(), "ready");
        let log = fs::read_to_string(paths.log_file()).unwrap();
        assert!(log.contains("[fake] > {\"type\":\"hello\""), "{log}");
        assert!(
            log.contains("magic/palette/plugins/fake"),
            "hello dirs: {log}"
        );
        host.shutdown();

        // tamper: the next start is refused with the update hint
        fs::write(pdir.path().join("extra"), "x").unwrap();
        let e = Enabled {
            inst: Installed {
                lock: LockEntry {
                    sha256: "0".repeat(64),
                    ..LockEntry {
                        url: "u".into(),
                        commit: "0".repeat(40),
                        sha256: String::new(),
                    }
                },
                name: "fake".into(),
                market: "local".into(),
                dir: pdir.path().to_path_buf(),
            },
            manifest: crate::manifest::load(EXEC).unwrap().0,
        };
        let (host, mut modes) = Host::build(&cfg, vec![e], &tx);
        let (s, rx) = Sink::pair(3, "fake.things");
        modes[0].query(&Query::default(), s);
        let a = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            matches!(&a.msg, PluginMsg::Items { items, .. } if items[0].title.contains("files changed")),
            "{a:?}"
        );
        host.shutdown();
    }

    #[test]
    fn spawn_specs() {
        let (m, _) = crate::manifest::load(EXEC).unwrap();
        let d = std::path::Path::new("/p/fake");
        let s = spawn_spec(&m, d, None).unwrap();
        assert_eq!(s.argv, vec!["sh", "fakeplugin"]);
        assert_eq!(s.cwd, d);
        let mut m2 = m.clone();
        m2.exec = vec!["./bin/run".into(), "--x".into()];
        assert_eq!(
            spawn_spec(&m2, d, None).unwrap().argv,
            vec!["/p/fake/bin/run", "--x"]
        );
        m2.exec = vec!["/bin/sh".into()];
        assert!(spawn_spec(&m2, d, None).is_err());
        m2.runtime = Runtime::Bundled;
        assert!(spawn_spec(&m2, d, None).is_err());
        assert_eq!(
            spawn_spec(&m2, d, Some(std::path::Path::new("/usr/bin/magic-palette")))
                .unwrap()
                .argv,
            vec!["/usr/bin/magic-palette", "--plugin", "fake"]
        );
    }
}
