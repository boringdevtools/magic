//! Mode `repos` (prefix `eee`): the repos `magic repo` (eee) lists, in eee's frequency order.
//! Enter opens a terminal in the repo; actions: file manager, CLI explorer, copy path. The list
//! comes from `magic repo --json` (cached 10 s). Nothing is recorded in eee's usage files.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Badge, Effect, Item, ItemAction, Tone};

use super::{TIMEOUT, find_magic, on_path, run};

const CACHE: Duration = Duration::from_secs(10);
const EXPLORERS: [&str; 5] = ["yazi", "lf", "nnn", "ranger", "broot"];

#[derive(Debug, Clone, PartialEq)]
pub struct Repo {
    pub name: String,
    pub path: String,
    pub recent: u64,
    /// eee favorite number (1-based), 0 = none.
    pub fav: u64,
}

/// Parse `magic repo --json`; entries without an absolute path are dropped.
pub fn parse_repos(json: &str) -> Result<Vec<Repo>, String> {
    let v: serde_json::Value =
        serde_json::from_str(json.trim()).map_err(|e| format!("magic repo --json: {e}"))?;
    let arr = v.as_array().ok_or("magic repo --json: not an array")?;
    Ok(arr
        .iter()
        .filter_map(|e| {
            let path = e.get("path")?.as_str()?;
            Some(Repo {
                name: e.get("name")?.as_str()?.to_string(),
                path: path.to_string(),
                recent: e.get("recent").and_then(|r| r.as_u64()).unwrap_or(0),
                fav: e.get("fav").and_then(|r| r.as_u64()).unwrap_or(0),
            })
        })
        .filter(|r| r.path.starts_with('/'))
        .collect())
}

/// `/home/me/x` -> `~/x`.
fn tidy(path: &str, home: &str) -> String {
    if !home.is_empty() && (path == home || path.starts_with(&format!("{home}/"))) {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_string()
    }
}

/// Rows in the given order, filtered by a case-insensitive substring of the name.
pub fn rows(repos: &[Repo], query: &str, home: &str) -> Vec<Item> {
    let q = query.trim().to_lowercase();
    repos
        .iter()
        .filter(|r| q.is_empty() || r.name.to_lowercase().contains(&q))
        .map(|r| {
            let act = |id: &str, title: &str| ItemAction {
                id: id.into(),
                title: title.into(),
                ..Default::default()
            };
            Item {
                subtitle: Some(tidy(&r.path, home)),
                score: Some(0.0),
                ephemeral: false,
                badge: if r.fav > 0 {
                    Some(Badge {
                        text: format!("★{}", r.fav),
                        tone: Tone::Info,
                    })
                } else {
                    (r.recent > 0).then(|| Badge {
                        text: format!("{}×", r.recent),
                        tone: Tone::Info,
                    })
                },
                actions: vec![
                    act("open", "Open in file manager"),
                    act("explore", "Open in CLI explorer"),
                    act("copy_path", "Copy path"),
                ],
                ..Item::new(format!("repo:{}", r.path), &r.name)
            }
        })
        .collect()
}

/// Terminal command that starts `$SHELL` in `dir`.
pub fn shell_argv(dir: &str) -> Vec<String> {
    ["sh", "-c", "cd \"$1\" && exec \"${SHELL:-sh}\"", "sh", dir]
        .map(String::from)
        .to_vec()
}

/// Terminal command that runs `words` (an explorer) in `dir`, with `dir` as the last argument.
pub fn explore_argv(words: &[String], dir: &str) -> Vec<String> {
    let mut v: Vec<String> = [
        "sh",
        "-c",
        "cd \"$1\" && shift && exec \"$@\" \"$PWD\"",
        "sh",
        dir,
    ]
    .map(String::from)
    .to_vec();
    v.extend(words.iter().cloned());
    v
}

/// `$MAGIC_EEE_EXPLORER` words, else the first known explorer `which` finds.
pub fn explorer_words(env: Option<&str>, which: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    let words: Vec<String> = env
        .map(|e| e.split_whitespace().map(String::from).collect())
        .unwrap_or_default();
    if !words.is_empty() {
        return Some(words);
    }
    EXPLORERS
        .iter()
        .find(|p| which(p))
        .map(|p| vec![p.to_string()])
}

fn opener() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    }
}

type Cache = Arc<Mutex<Option<(Instant, Vec<Repo>)>>>;

struct Repos {
    meta: ModeMeta,
    cache: Cache,
    /// Tests only; normally `find_magic()` per query.
    bin: Option<PathBuf>,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Repos {
        meta: ctx.meta,
        cache: Cache::default(),
        bin: None,
    })
}

fn load(bin: &Path, cache: &Cache) -> Result<Vec<Repo>, String> {
    if let Some((at, list)) = cache.lock().unwrap().as_ref()
        && at.elapsed() < CACHE
    {
        return Ok(list.clone());
    }
    let out = run(bin, &["repo", "--json"], &[], TIMEOUT)?;
    if out.code != 0 {
        let msg = out.stderr.lines().next().unwrap_or("failed");
        return Err(format!("magic repo --json: {msg}"));
    }
    let list = parse_repos(&out.stdout)?;
    *cache.lock().unwrap() = Some((Instant::now(), list.clone()));
    Ok(list)
}

impl Mode for Repos {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let Some(bin) = self.bin.clone().or_else(find_magic) else {
            return sink.error("the magic binary was not found (set MAGIC_PALETTE_MAGIC_BIN)");
        };
        let (cache, text) = (self.cache.clone(), q.text.clone());
        std::thread::spawn(move || match load(&bin, &cache) {
            Err(e) => sink.error(e),
            Ok(l) if l.is_empty() => sink.empty("No repos in ~/github.com"),
            Ok(l) => {
                let home = std::env::var("HOME").unwrap_or_default();
                let r = rows(&l, &text, &home);
                if r.is_empty() {
                    sink.empty("No matching repos")
                } else {
                    sink.items(r)
                }
            }
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some(path) = a
            .item
            .as_deref()
            .and_then(|i| i.strip_prefix("repo:"))
            .filter(|p| p.starts_with('/'))
        else {
            return sink.error("not a repo item");
        };
        match a.action.as_str() {
            "open" => {
                sink.effect(Effect::RunBackground {
                    argv: vec![opener().into(), path.into()],
                    notify: false,
                });
                sink.effect(Effect::Hide);
            }
            "explore" => {
                let env = std::env::var("MAGIC_EEE_EXPLORER").ok();
                let Some(w) = explorer_words(env.as_deref(), on_path) else {
                    return sink.error(
                        "no CLI explorer found (set MAGIC_EEE_EXPLORER or install yazi, lf, nnn, ranger, broot)",
                    );
                };
                sink.effect(Effect::RunTerminal {
                    argv: explore_argv(&w, path),
                });
                sink.effect(Effect::Hide);
            }
            "copy_path" => sink.effect(Effect::Copy {
                text: path.into(),
                keep: false,
                secret: false,
            }),
            _ => {
                sink.effect(Effect::RunTerminal {
                    argv: shell_argv(path),
                });
                sink.effect(Effect::Hide);
            }
        }
        sink.done(None);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::fake_bin;
    use super::*;
    use palette_core::modes::{Answer, ModeMeta};
    use palette_core::proto::PluginMsg;
    use std::sync::mpsc::Receiver;

    const JSON: &str = r#"[{"name":"b/two","path":"/h/github.com/b/two","recent":3,"uses":9},
        {"name":"a/One","path":"/h/github.com/a/One","recent":0,"uses":0,"fav":2},
        {"name":"x/rel","path":"rel","recent":0,"uses":0}]"#;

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

    fn mode(bin: Option<PathBuf>) -> Repos {
        Repos {
            meta: ModeMeta::default(),
            cache: Cache::default(),
            bin,
        }
    }

    fn q(text: &str) -> Query {
        Query {
            id: 1,
            text: text.into(),
            ..Default::default()
        }
    }

    #[test]
    fn rows_keep_order_filter_and_badge() {
        let l = parse_repos(JSON).unwrap();
        assert_eq!(l.len(), 2); // relative path dropped
        let r = rows(&l, "", "/h");
        assert_eq!(r[0].id, "repo:/h/github.com/b/two");
        assert_eq!(r[0].subtitle.as_deref(), Some("~/github.com/b/two"));
        assert_eq!(r[0].badge.as_ref().unwrap().text, "3×");
        assert_eq!(r[1].badge.as_ref().unwrap().text, "★2");
        assert!(r[0].score == Some(0.0));
        let f = rows(&l, " ONE", "/h");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].title, "a/One");
        assert!(parse_repos("nope").is_err());
    }

    #[test]
    fn query_runs_fake_magic() {
        let d = tempfile::tempdir().unwrap();
        let b = fake_bin(
            d.path(),
            &format!("[ \"$1 $2\" = \"repo --json\" ] || exit 9\ncat <<'EOF'\n{JSON}\nEOF"),
        );
        let mut m = mode(Some(b));
        let (sink, rx) = Sink::pair(1, "repos");
        m.query(&q("two"), sink);
        match drain(&rx).last().unwrap() {
            PluginMsg::Items { items, .. } => {
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].title, "b/two");
            }
            e => panic!("{e:?}"),
        }
        // empty list
        let b = fake_bin(d.path(), "echo '[]'");
        let (sink, rx) = Sink::pair(2, "repos");
        mode(Some(b)).query(&q(""), sink);
        match drain(&rx).last().unwrap() {
            PluginMsg::Items {
                items, empty_text, ..
            } => {
                assert!(items.is_empty());
                assert_eq!(empty_text.as_deref(), Some("No repos in ~/github.com"));
            }
            e => panic!("{e:?}"),
        }
        // failure
        let b = fake_bin(d.path(), "echo boom >&2; exit 1");
        let (sink, rx) = Sink::pair(3, "repos");
        mode(Some(b)).query(&q(""), sink);
        assert!(
            matches!(drain(&rx).last().unwrap(), PluginMsg::Error { message, .. } if message.contains("boom"))
        );
    }

    #[test]
    fn explorer_and_argv() {
        let w = |s: &str| s.to_string();
        assert_eq!(
            explorer_words(Some("hx -x"), |_| false),
            Some(vec![w("hx"), w("-x")])
        );
        assert_eq!(
            explorer_words(None, |p| p == "lf" || p == "nnn"),
            Some(vec![w("lf")])
        );
        assert_eq!(explorer_words(Some(" "), |_| false), None);
        let a = explore_argv(&[w("yazi")], "/r");
        assert_eq!(a[4..], ["/r", "yazi"]);
        assert_eq!(shell_argv("/r")[4], "/r");
    }

    fn act(m: &mut Repos, action: &str, item: &str) -> Vec<PluginMsg> {
        let (sink, rx) = Sink::pair(5, "repos");
        m.action(
            &ActionReq {
                id: 5,
                action: action.into(),
                item: Some(item.into()),
                ..Default::default()
            },
            sink,
        );
        drain(&rx)
    }

    #[test]
    fn actions() {
        let mut m = mode(None);
        let m1 = act(&mut m, "default", "repo:/r/a b");
        assert!(
            matches!(&m1[0], PluginMsg::Effect { effect: Effect::RunTerminal { argv }, .. } if argv[4] == "/r/a b")
        );
        assert!(matches!(
            &m1[1],
            PluginMsg::Effect {
                effect: Effect::Hide,
                ..
            }
        ));
        assert!(matches!(m1.last().unwrap(), PluginMsg::Done { .. }));
        let c = act(&mut m, "copy_path", "repo:/r/x");
        assert!(
            matches!(&c[0], PluginMsg::Effect { effect: Effect::Copy { text, keep: false, secret: false }, .. } if text == "/r/x")
        );
        let o = act(&mut m, "open", "repo:/r/x");
        assert!(
            matches!(&o[0], PluginMsg::Effect { effect: Effect::RunBackground { argv, .. }, .. } if argv[1] == "/r/x")
        );
        let bad = act(&mut m, "default", "repo:relative");
        assert!(matches!(bad.last().unwrap(), PluginMsg::Error { .. }));
    }
}
