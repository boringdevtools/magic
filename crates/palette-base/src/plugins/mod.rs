//! Built-in mode: plugin manager (`pl`): every base mode (`[base] disable`) and every installed
//! plugin (bundled or from a marketplace) with its state (enabled / disabled / broken). Enter
//! toggles it through `palette_core::manage` (the code `magic palette plugin enable|disable`
//! uses), then restarts the daemon: modes are built once at start, so a live swap of a running
//! plugin child and the engine's mode list is not attempted (restart = `magic palette quit`,
//! then `show` starts a fresh daemon).

use palette_core::host::registry::{self, Installed, lock_key};
use palette_core::manage::{self, Done};
use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::paths::Paths;
use palette_core::proto::{Badge, Effect, Item, ItemAction, Tone};
use std::path::PathBuf;

/// Base modes the manager never lists: the plumbing and the manager itself (no lock-out).
const HIDDEN: &[&str] = &["search", "runner", "tools", "plugins"];

fn badge(text: &str, tone: Tone) -> Option<Badge> {
    Some(Badge {
        text: text.into(),
        tone,
    })
}

fn toggle(on: bool) -> ItemAction {
    ItemAction {
        id: "toggle".into(),
        title: if on { "Disable" } else { "Enable" }.into(),
        ..Default::default()
    }
}

/// One row per toggleable base mode.
pub fn base_rows(metas: &[ModeMeta], disabled: &[String]) -> Vec<Item> {
    metas
        .iter()
        .filter(|m| !HIDDEN.contains(&m.id.as_str()))
        .map(|m| {
            let on = !disabled.contains(&m.id);
            let prefix = if m.prefix.is_empty() {
                String::new()
            } else {
                format!(" · >{}", m.prefix)
            };
            Item {
                subtitle: Some(format!("built-in{prefix} · {}", m.placeholder)),
                badge: if on {
                    badge("enabled", Tone::Ok)
                } else {
                    badge("disabled", Tone::Warn)
                },
                section: Some("Built-in modes".into()),
                actions: vec![toggle(on)],
                ..Item::new(format!("base:{}", m.id), &m.title)
            }
        })
        .collect()
}

/// One row per installed plugin: version, market and summary in the subtitle.
pub fn plugin_rows(paths: &Paths, enabled_entries: &[String]) -> Vec<Item> {
    let all = match registry::installed(paths) {
        Ok(a) => a,
        Err(e) => return vec![Item::new("note", format!("Plugin lock unreadable: {e}"))],
    };
    all.iter()
        .map(|inst| {
            let id = format!("plugin:{}", lock_key(&inst.name, &inst.market));
            let on = enabled_entries
                .iter()
                .any(|e| manage::entry_matches(e, inst));
            let health = registry::verify(inst)
                .map_err(|e| e.message())
                .and_then(|()| registry::load_manifest(&inst.dir));
            match health {
                Ok(m) => Item {
                    subtitle: Some(format!("v{} · {} · {}", m.version, inst.market, m.summary)),
                    badge: if on {
                        badge("enabled", Tone::Ok)
                    } else {
                        badge("disabled", Tone::Warn)
                    },
                    section: Some("Plugins".into()),
                    actions: vec![toggle(on)],
                    ..Item::new(id, &inst.name)
                },
                Err(msg) => Item {
                    subtitle: Some(format!("{} · {msg}", inst.market)),
                    badge: badge("broken", Tone::Bad),
                    section: Some("Plugins".into()),
                    ..Item::new(id, &inst.name)
                },
            }
        })
        .collect()
}

/// Argv that restarts the daemon: `quit`, then `show` auto-starts a new one. `magic` is looked
/// up beside the running binary first, then on `PATH`.
pub fn restart_argv(exe: Option<PathBuf>) -> Vec<String> {
    let magic = exe
        .and_then(|e| e.parent().map(|d| d.join("magic")))
        .filter(|p| p.is_file())
        .map_or_else(|| "magic".to_string(), |p| p.to_string_lossy().into_owned());
    let q = format!("'{}'", magic.replace('\'', "'\\''"));
    vec![
        "sh".into(),
        "-c".into(),
        format!("sleep 0.3; {q} palette quit; sleep 0.3; {q} palette show"),
    ]
}

fn installed_by_key(paths: &Paths, key: &str) -> Option<Installed> {
    registry::installed(paths)
        .ok()?
        .into_iter()
        .find(|i| lock_key(&i.name, &i.market) == key)
}

/// Flip the state of the row `id` (`base:<mode>` or `plugin:<name>@<market>`); returns what
/// the row is now ("enabled" / "disabled") and whether the file changed.
pub fn flip(paths: &Paths, id: &str) -> Result<(String, &'static str), String> {
    let table = manage::load_table(paths).map_err(|f| f.message())?;
    if let Some(mode) = id.strip_prefix("base:") {
        let now_off = !manage::base_disabled(&table).iter().any(|d| d == mode);
        manage::set_base_disabled(paths, mode, now_off).map_err(|f| f.message())?;
        return Ok((
            mode.to_string(),
            if now_off { "disabled" } else { "enabled" },
        ));
    }
    let key = id.strip_prefix("plugin:").ok_or("unknown row")?;
    let inst = installed_by_key(paths, key).ok_or_else(|| format!("{key} is not installed"))?;
    if manage::is_enabled(&table, &inst) {
        manage::disable(paths, &inst).map_err(|f| f.message())?;
        Ok((inst.name, "disabled"))
    } else {
        match manage::enable(paths, &inst) {
            Ok(Done::Changed | Done::Unchanged) => Ok((inst.name, "enabled")),
            Err(f) => Err(f.lines.join("; ")),
        }
    }
}

struct Plugins {
    meta: ModeMeta,
    paths: Paths,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Plugins {
        meta: ctx.meta,
        paths: ctx.paths,
    })
}

impl Mode for Plugins {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, _q: &Query, sink: Sink) {
        let table = match manage::load_table(&self.paths) {
            Ok(t) => t,
            Err(f) => return sink.error(f.message()),
        };
        let mut rows = base_rows(&crate::metas(), &manage::base_disabled(&table));
        rows.extend(plugin_rows(&self.paths, &manage::enabled_list(&table)));
        sink.items(rows);
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some(id) = a.item.as_deref() else {
            return sink.done(None);
        };
        // Broken rows and the note have no action: Enter does nothing.
        if !(id.starts_with("base:") || id.starts_with("plugin:")) {
            return sink.done(None);
        }
        match flip(&self.paths, id) {
            Ok((name, state)) => {
                sink.effect(Effect::Notify {
                    title: "Plugins".into(),
                    body: format!("{name} {state}: restarting the palette"),
                });
                sink.effect(Effect::RunBackground {
                    argv: restart_argv(std::env::current_exe().ok()),
                    notify: false,
                });
                sink.done(None);
            }
            Err(e) => sink.error(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::host::registry::{Lock, LockEntry, lock_to_string};
    use palette_core::modes::meta;
    use palette_core::paths::Env;
    use std::fs;

    const C40: &str = "0123456789abcdef0123456789abcdef01234567";

    fn paths(d: &std::path::Path) -> Paths {
        Paths::from(&Env {
            home: Some(d.to_string_lossy().into_owned()),
            ..Env::default()
        })
    }

    fn install(p: &Paths, l: &mut Lock, name: &str, market: &str, prefix: &str, tamper: bool) {
        let dir = p.plugin_install(market, name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("plugin.toml"),
            format!(
                "schema = 1\nprotocol = 1\nname = \"{name}\"\nversion = \"0.2.0\"\n\
                 summary = \"does {name}\"\nruntime = \"declarative\"\n[[mode]]\nid = \"x\"\n\
                 prefix = \"{prefix}\"\ntitle = \"X\"\n[[mode.item]]\ntitle = \"t\"\ncopy = \"c\"\n"
            ),
        )
        .unwrap();
        let sha = palette_core::host::hash::dir_sha256(&dir).unwrap();
        if tamper {
            fs::write(dir.join("extra"), "x").unwrap();
        }
        l.plugin.insert(
            lock_key(name, market),
            LockEntry {
                url: "https://example.com/x".into(),
                commit: C40.into(),
                sha256: sha,
            },
        );
    }

    fn setup() -> (tempfile::TempDir, Paths) {
        let d = tempfile::tempdir().unwrap();
        let p = paths(d.path());
        let mut l = Lock::default();
        install(&p, &mut l, "good", "m1", "zq", false);
        install(&p, &mut l, "bad", "m1", "zr", true);
        fs::create_dir_all(p.lock_file().parent().unwrap()).unwrap();
        fs::write(p.lock_file(), lock_to_string(&l)).unwrap();
        (d, p)
    }

    #[test]
    fn base_rows_skip_plumbing_and_show_state() {
        let metas = vec![
            meta("search", "", "Search", ""),
            meta("plugins", "pl", "Plugins", ""),
            meta("wifi", "w", "Wi-Fi", "Join a network"),
            meta("files", "o", "Files", "Find a file"),
        ];
        let r = base_rows(&metas, &["wifi".to_string()]);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].id, "base:wifi");
        assert_eq!(r[0].badge.as_ref().unwrap().text, "disabled");
        assert_eq!(r[0].actions[0].title, "Enable");
        assert_eq!(r[1].badge.as_ref().unwrap().text, "enabled");
        assert_eq!(r[1].actions[0].title, "Disable");
        assert_eq!(
            r[1].subtitle.as_deref(),
            Some("built-in · >o · Find a file")
        );
    }

    #[test]
    fn plugin_rows_enabled_disabled_broken() {
        let (_d, p) = setup();
        let r = plugin_rows(&p, &["good".to_string()]);
        assert_eq!(r.len(), 2);
        let bad = r.iter().find(|i| i.title == "bad").unwrap();
        let good = r.iter().find(|i| i.title == "good").unwrap();
        assert_eq!(good.id, "plugin:good@m1");
        assert_eq!(good.badge.as_ref().unwrap().text, "enabled");
        assert_eq!(good.subtitle.as_deref(), Some("v0.2.0 · m1 · does good"));
        assert_eq!(bad.badge.as_ref().unwrap().text, "broken");
        assert!(bad.actions.is_empty());
        let r = plugin_rows(&p, &[]);
        let good = r.iter().find(|i| i.title == "good").unwrap();
        assert_eq!(good.badge.as_ref().unwrap().text, "disabled");
    }

    #[test]
    fn flip_plugin_and_base_write_palette_toml() {
        let (_d, p) = setup();
        assert_eq!(flip(&p, "plugin:good@m1").unwrap().1, "enabled");
        let t = manage::load_table(&p).unwrap();
        assert_eq!(manage::enabled_list(&t), ["good"]);
        assert_eq!(flip(&p, "plugin:good@m1").unwrap().1, "disabled");
        assert!(manage::enabled_list(&manage::load_table(&p).unwrap()).is_empty());
        // a changed plugin cannot be enabled
        assert!(flip(&p, "plugin:bad@m1").unwrap_err().contains("changed"));
        assert_eq!(flip(&p, "base:wifi").unwrap().1, "disabled");
        assert_eq!(flip(&p, "base:wifi").unwrap().1, "enabled");
        assert!(manage::base_disabled(&manage::load_table(&p).unwrap()).is_empty());
        assert!(
            flip(&p, "plugin:nope@m1")
                .unwrap_err()
                .contains("not installed")
        );
    }

    #[test]
    fn enable_refuses_a_reserved_prefix() {
        let d = tempfile::tempdir().unwrap();
        let p = paths(d.path());
        let mut l = Lock::default();
        install(&p, &mut l, "clash", "m1", "w", false); // `w` = wifi
        fs::create_dir_all(p.lock_file().parent().unwrap()).unwrap();
        fs::write(p.lock_file(), lock_to_string(&l)).unwrap();
        let e = flip(&p, "plugin:clash@m1").unwrap_err();
        assert!(e.contains("prefix clash"), "{e}");
    }

    #[test]
    fn restart_argv_quotes_and_falls_back_to_path() {
        let a = restart_argv(None);
        assert_eq!(a[..2], ["sh", "-c"]);
        assert_eq!(
            a[2],
            "sleep 0.3; 'magic' palette quit; sleep 0.3; 'magic' palette show"
        );
    }
}
