//! Mode `power` (prefix `pp`): switch the power profile. Fronts `magic pp` (power-profiles-daemon,
//! the PowerProfiles D-Bus API via busctl (also tuned-ppd), tuned-adm, macOS pmset; first found
//! wins), so the palette gets the same backend chain as the CLI. Rows: the profiles the backend
//! lists (`magic pp list`), least to most performance, the active one (`magic pp status`) badged.
//! Enter runs `magic pp <profile>`; an error (e.g. pmset without root) stays in the palette.

use std::path::{Path, PathBuf};

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Badge, Item, Tone};

use super::{TIMEOUT, find_magic, run};

/// (profile name, title, subtitle, short words that match it).
const PROFILES: [(&str, &str, &str, &[&str]); 3] = [
    (
        "power-saver",
        "Power saver",
        "Longer battery, slower",
        &["s", "saver", "save", "eco", "battery", "low"],
    ),
    (
        "balanced",
        "Balanced",
        "Default trade-off",
        &["b", "bal", "normal", "auto"],
    ),
    (
        "performance",
        "Performance",
        "Fastest, more power and heat",
        &["p", "perf", "high", "max", "turbo"],
    ),
];

/// `magic pp list`: one profile name per line; unknown names are dropped, order is fixed.
pub fn parse_list(out: &str) -> Vec<&'static str> {
    let names: Vec<&str> = out.lines().map(str::trim).collect();
    PROFILES
        .iter()
        .map(|p| p.0)
        .filter(|n| names.contains(n))
        .collect()
}

/// Rows for `available` (fixed order), filtered by `query`: a substring of the title or profile
/// name, or one of the short words (`s`, `perf`, …).
pub fn rows(available: &[&str], active: Option<&str>, query: &str) -> Vec<Item> {
    let q = query.trim().to_lowercase();
    PROFILES
        .iter()
        .filter(|p| available.contains(&p.0))
        .filter(|(name, title, _, words)| {
            q.is_empty()
                || name.contains(&q)
                || title.to_lowercase().contains(&q)
                || words.contains(&q.as_str())
        })
        .map(|(name, title, sub, _)| Item {
            subtitle: Some(format!("{sub} · {name}")),
            score: Some(0.0),
            ephemeral: true,
            badge: (active == Some(*name)).then(|| Badge {
                text: "active".into(),
                tone: Tone::Ok,
            }),
            ..Item::new(format!("power:{name}"), *title)
        })
        .collect()
}

/// A failed `magic pp …`: its first two stderr lines (error + hint), without the `magic: `
/// prefix.
fn first_err(stderr: &str, fallback: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(2)
        .collect();
    if lines.is_empty() {
        return fallback.to_string();
    }
    let msg = lines.join(" — ");
    msg.strip_prefix("magic: ").unwrap_or(&msg).to_string()
}

/// `(available, active)` from `magic pp list` and `magic pp status`.
fn load(bin: &Path) -> Result<(Vec<&'static str>, Option<String>), String> {
    let list = run(bin, &["pp", "list"], &[], TIMEOUT)?;
    if list.code != 0 {
        return Err(first_err(&list.stderr, "magic pp list failed"));
    }
    let available = parse_list(&list.stdout);
    // An unknown active profile (e.g. a custom tuned one) only loses the badge.
    let active = run(bin, &["pp", "status"], &[], TIMEOUT)
        .ok()
        .filter(|o| o.code == 0)
        .map(|o| o.stdout.trim().to_string());
    Ok((available, active))
}

struct Power {
    meta: ModeMeta,
    /// Tests only; normally `find_magic()` per query.
    bin: Option<PathBuf>,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Power {
        meta: ctx.meta,
        bin: None,
    })
}

const NO_MAGIC: &str = "the magic binary was not found (set MAGIC_PALETTE_MAGIC_BIN)";

impl Mode for Power {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let Some(bin) = self.bin.clone().or_else(find_magic) else {
            return sink.error(NO_MAGIC);
        };
        let text = q.text.clone();
        std::thread::spawn(move || match load(&bin) {
            Err(e) => sink.error(e),
            Ok((available, active)) => {
                let r = rows(&available, active.as_deref(), &text);
                if r.is_empty() {
                    sink.empty("No matching power profile")
                } else {
                    sink.items(r)
                }
            }
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some(name) = a
            .item
            .as_deref()
            .and_then(|i| i.strip_prefix("power:"))
            .and_then(|n| PROFILES.iter().find(|p| p.0 == n))
            .map(|p| p.0)
        else {
            return sink.error("not a power profile");
        };
        let Some(bin) = self.bin.clone().or_else(find_magic) else {
            return sink.error(NO_MAGIC);
        };
        std::thread::spawn(move || match run(&bin, &["pp", name], &[], TIMEOUT) {
            Err(e) => sink.error(e),
            Ok(o) if o.code != 0 => sink.error(first_err(&o.stderr, "magic pp failed")),
            Ok(_) => sink.done(None),
        });
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::fake_bin;
    use super::*;
    use palette_core::modes::Answer;
    use palette_core::proto::PluginMsg;
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    fn drain(rx: &Receiver<Answer>) -> Vec<PluginMsg> {
        let mut out = Vec::new();
        loop {
            let a = rx.recv_timeout(Duration::from_secs(20)).expect("terminal");
            let t = a.msg.is_terminal();
            out.push(a.msg);
            if t {
                return out;
            }
        }
    }

    fn mode(bin: PathBuf) -> Power {
        Power {
            meta: ModeMeta::default(),
            bin: Some(bin),
        }
    }

    fn ids(r: &[Item]) -> Vec<&str> {
        r.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn list_keeps_known_names_in_fixed_order() {
        assert_eq!(
            parse_list("performance\nbalanced\npower-saver\n"),
            ["power-saver", "balanced", "performance"]
        );
        assert_eq!(
            parse_list(" balanced \nweird\npower-saver"),
            ["power-saver", "balanced"]
        );
        assert!(parse_list("").is_empty());
    }

    #[test]
    fn rows_badge_active_and_filter() {
        let all = ["power-saver", "balanced", "performance"];
        let r = rows(&all, Some("balanced"), "");
        assert_eq!(
            ids(&r),
            ["power:power-saver", "power:balanced", "power:performance"]
        );
        assert_eq!(r[1].badge.as_ref().unwrap().text, "active");
        assert!(r[0].badge.is_none() && r[2].badge.is_none());
        assert_eq!(r[0].title, "Power saver");
        assert!(r.iter().all(|i| i.score == Some(0.0)));
        assert_eq!(ids(&rows(&all, None, "PERF")), ["power:performance"]);
        assert_eq!(ids(&rows(&all, None, "s")), ["power:power-saver"]);
        assert_eq!(ids(&rows(&all, None, "battery")), ["power:power-saver"]);
        assert_eq!(ids(&rows(&all, None, "bal")), ["power:balanced"]);
        // pmset offers no performance row
        assert_eq!(
            ids(&rows(&["power-saver", "balanced"], None, "")),
            ["power:power-saver", "power:balanced"]
        );
        assert!(rows(&all, None, "xyz").is_empty());
    }

    #[test]
    fn query_runs_magic_pp() {
        let d = tempfile::tempdir().unwrap();
        let b = fake_bin(
            d.path(),
            "case \"$*\" in\n  'pp list') printf 'power-saver\\nbalanced\\nperformance\\n' ;;\n  'pp status') echo performance ;;\n  *) exit 9 ;;\nesac",
        );
        let (sink, rx) = Sink::pair(1, "power");
        mode(b).query(
            &Query {
                id: 1,
                ..Default::default()
            },
            sink,
        );
        match drain(&rx).last().unwrap() {
            PluginMsg::Items { items, .. } => {
                assert_eq!(items.len(), 3);
                assert_eq!(items[2].badge.as_ref().unwrap().text, "active");
            }
            e => panic!("{e:?}"),
        }
        // no backend: magic's error and hint reach the palette
        let b = fake_bin(
            d.path(),
            "echo 'magic: no power profile backend found' >&2\necho '  install x' >&2\nexit 1",
        );
        let (sink, rx) = Sink::pair(2, "power");
        mode(b).query(&Query::default(), sink);
        assert!(matches!(
            drain(&rx).last().unwrap(),
            PluginMsg::Error { message, .. } if message == "no power profile backend found — install x"
        ));
    }

    fn act(m: &mut Power, item: &str) -> Vec<PluginMsg> {
        let (sink, rx) = Sink::pair(5, "power");
        m.action(
            &ActionReq {
                id: 5,
                action: "default".into(),
                item: Some(item.into()),
                ..Default::default()
            },
            sink,
        );
        drain(&rx)
    }

    #[test]
    fn action_sets_profile_or_reports_error() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("log");
        let b = fake_bin(
            d.path(),
            &format!(
                "echo \"$*\" >> '{}'\n[ \"$2\" = power-saver ] && {{ echo 'magic: pmset needs root' >&2; exit 1; }}\nexit 0",
                log.display()
            ),
        );
        let mut m = mode(b);
        assert!(matches!(
            act(&mut m, "power:performance").last().unwrap(),
            PluginMsg::Done { .. }
        ));
        assert!(matches!(
            act(&mut m, "power:power-saver").last().unwrap(),
            PluginMsg::Error { message, .. } if message == "pmset needs root"
        ));
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "pp performance\npp power-saver\n"
        );
        // never passes an arbitrary word to magic
        assert!(matches!(
            act(&mut m, "power:--help").last().unwrap(),
            PluginMsg::Error { .. }
        ));
        assert!(matches!(
            act(&mut m, "x").last().unwrap(),
            PluginMsg::Error { .. }
        ));
    }
}
