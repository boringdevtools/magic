//! The example plugins in `docs/plugins/examples/` must lint, match their index and answer as
//! the docs say. They are installed the way `magic palette plugin install` leaves them (files
//! under `<data>/plugins/<market>/<name>`, a `lock.toml` entry with the dir sha256), found through
//! `registry::enabled` and driven through `Host::build` + the engine (like `magic-palette query`)
//! or straight through `Mode::action` / `Mode::preview`. Exec examples skip when their
//! interpreter (`sh`, `python3`) is missing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use palette_core::engine::state::Engine;
use palette_core::host::registry::{self, Lock, LockEntry};
use palette_core::host::{Host, HostConfig, hash};
use palette_core::manifest;
use palette_core::model::{PaletteKey, View};
use palette_core::modes::{ActionReq, Answer, Mode, Sink};
use palette_core::paths::{Env, Paths};
use palette_core::proto::{Effect, PluginMsg, PreviewFormat, StepKind};

const WAIT: Duration = Duration::from_secs(5);

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plugins/examples")
}

fn example_names() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(examples())
        .unwrap()
        .filter_map(|e| {
            let e = e.ok()?;
            e.path()
                .join("plugin.toml")
                .is_file()
                .then(|| e.file_name().to_string_lossy().into_owned())
        })
        .collect();
    v.sort();
    v
}

fn have(prog: &str) -> bool {
    std::process::Command::new(prog)
        .args(["-c", ""])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dst);
        } else {
            // fs::copy keeps the mode bits (the exec bit is part of the dir sha256)
            std::fs::copy(e.path(), &dst).unwrap();
        }
    }
}

/// A temp XDG root with `names` installed from market `docs` and enabled.
struct Rig {
    _tmp: tempfile::TempDir,
    paths: Paths,
}

impl Rig {
    fn new(names: &[&str]) -> Rig {
        let tmp = tempfile::tempdir().unwrap();
        let p = |s: &str| Some(tmp.path().join(s).to_string_lossy().into_owned());
        let paths = Paths::from(&Env {
            home: p("home"),
            config: p("config"),
            data: p("data"),
            state: p("state"),
            cache: p("cache"),
            runtime: p("run"),
            uid: 0,
        });
        let mut lock = Lock::default();
        for n in names {
            let dir = paths.plugin_install("docs", n);
            copy_dir(&examples().join(n), &dir);
            lock.plugin.insert(
                registry::lock_key(n, "docs"),
                LockEntry {
                    url: "file:///docs/plugins/examples".into(),
                    commit: "0".repeat(40),
                    sha256: hash::dir_sha256(&dir).unwrap(),
                },
            );
        }
        std::fs::create_dir_all(paths.lock_file().parent().unwrap()).unwrap();
        std::fs::write(paths.lock_file(), registry::lock_to_string(&lock)).unwrap();
        Rig { _tmp: tmp, paths }
    }

    /// Host + modes for the enabled plugins (the receiver keeps events not tied to a request).
    fn build(&self, names: &[&str]) -> (Host, Vec<Box<dyn Mode>>, Receiver<Answer>) {
        let want: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        let (enabled, errors) = registry::enabled(&self.paths, &want);
        assert!(errors.is_empty(), "{errors:?}");
        let cfg = HostConfig::new(self.paths.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        let (host, modes) = Host::build(&cfg, enabled, &tx);
        (host, modes, rx)
    }
}

fn take(modes: &mut Vec<Box<dyn Mode>>, id: &str) -> Box<dyn Mode> {
    let i = modes.iter().position(|m| m.meta().id == id).unwrap();
    modes.remove(i)
}

/// Every answer for one request, up to and including its terminal message.
fn answers(rx: &Receiver<Answer>) -> Vec<PluginMsg> {
    let mut out = Vec::new();
    loop {
        let a = rx.recv_timeout(WAIT).expect("an answer within 5 s");
        let end = a.msg.is_terminal();
        out.push(a.msg);
        if end {
            return out;
        }
    }
}

fn action(
    m: &mut dyn Mode,
    id: u64,
    act: &str,
    item: Option<&str>,
    inputs: &[(&str, &str)],
) -> Vec<PluginMsg> {
    let (sink, rx) = Sink::pair(id, &m.meta().id.clone());
    let req = ActionReq {
        id,
        action: act.into(),
        item: item.map(String::from),
        inputs: inputs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<BTreeMap<_, _>>(),
    };
    m.action(&req, sink);
    answers(&rx)
}

/// `magic-palette query` in-process: type `text`, wait, return (title, subtitle) per row.
fn query(modes: Vec<Box<dyn Mode>>, text: &str) -> Vec<(String, String)> {
    let mut e = Engine::new(modes, None);
    e.show();
    e.set_text(text);
    assert!(e.settle(WAIT), "answers within 5 s");
    e.all_rows()
        .into_iter()
        .map(|r| (r.title, r.subtitle.unwrap_or_default()))
        .collect()
}

#[test]
fn examples_lint_clean() {
    let names = example_names();
    assert_eq!(names, ["quicklinks", "stamp", "todo"]);
    for n in &names {
        let text = std::fs::read_to_string(examples().join(n).join("plugin.toml")).unwrap();
        let (m, warnings) = manifest::load(&text).unwrap_or_else(|e| panic!("{n}: {e:?}"));
        assert!(warnings.is_empty(), "{n}: {warnings:?}");
        assert_eq!(&m.name, n, "dir name = manifest name");
        let taken: Vec<(String, String)> = palette_core::modes::reserved_prefixes()
            .iter()
            .map(|p| (p.to_string(), "built-in".to_string()))
            .collect();
        assert!(manifest::prefix_clashes(&m, &taken).is_empty(), "{n}");
    }
}

#[test]
fn examples_index_is_current() {
    let text = std::fs::read_to_string(examples().join("palette-index.toml")).unwrap();
    let index: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(index["schema"].as_integer(), Some(1));
    let entries = index["plugin"].as_array().unwrap();
    let mut listed = Vec::new();
    for e in entries {
        let name = e["name"].as_str().unwrap();
        let dir = examples().join(e["path"].as_str().unwrap());
        let m = registry::load_manifest(&dir).unwrap();
        assert_eq!(m.name, name);
        assert_eq!(e["version"].as_str(), Some(m.version.as_str()), "{name}");
        assert_eq!(e["summary"].as_str(), Some(m.summary.as_str()), "{name}");
        let runtime = toml::Value::try_from(m.runtime).unwrap();
        assert_eq!(e["runtime"].as_str(), runtime.as_str(), "{name}");
        let got = hash::dir_sha256(&dir).unwrap();
        assert_eq!(
            e["sha256"].as_str(),
            Some(got.as_str()),
            "{name}: update sha256 in docs/plugins/examples/palette-index.toml"
        );
        listed.push(name.to_string());
    }
    listed.sort();
    assert_eq!(listed, example_names());
}

#[test]
fn quicklinks_declarative() {
    let rig = Rig::new(&["quicklinks"]);
    let (_host, modes, _rx) = rig.build(&["quicklinks"]);
    let ids: Vec<String> = modes.iter().map(|m| m.meta().id.clone()).collect();
    assert_eq!(ids, ["quicklinks.mdn", "quicklinks.links"]);
    assert_eq!(
        query(modes, ">md flexbox"),
        [("MDN: flexbox".to_string(), "MDN".to_string())]
    );

    let (_host, mut modes, _rx) = rig.build(&["quicklinks"]);
    let mut link = take(&mut modes, "quicklinks.mdn");
    let (sink, rx) = Sink::pair(1, "quicklinks.mdn");
    link.query(
        &palette_core::modes::Query {
            id: 1,
            text: "flex box".into(),
            submit: false,
            main: false,
        },
        sink,
    );
    let PluginMsg::Items { items, .. } = &answers(&rx)[0] else {
        panic!("items")
    };
    assert_eq!(
        items[0].url.as_deref(),
        Some("https://developer.mozilla.org/en-US/search?q=flex+box")
    );

    let rows = query(modes, ">ql ");
    let titles: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(titles, ["docs.rs", "Copy my e-mail signature", "Say hello"]);

    // Static items: ids are i0, i1, … in file order; `run` becomes run_background.
    let (_host, mut modes, _rx) = rig.build(&["quicklinks"]);
    let m = take(&mut modes, "quicklinks.links");
    let mut m = m;
    let a = action(m.as_mut(), 2, "default", Some("i2"), &[]);
    assert!(
        matches!(&a[0], PluginMsg::Effect { effect: Effect::RunBackground { argv, notify: true }, .. }
        if argv == &["notify-send", "quicklinks", "hello"])
    );
    let a = action(m.as_mut(), 3, "default", Some("i1"), &[]);
    assert!(
        matches!(&a[0], PluginMsg::Effect { effect: Effect::Copy { text, .. }, .. }
        if text == "-- \nsent from the palette")
    );
}

#[test]
fn stamp_exec_sh() {
    if !have("sh") {
        eprintln!("skip: no sh");
        return;
    }
    let rig = Rig::new(&["stamp"]);
    let (host, modes, _rx) = rig.build(&["stamp"]);
    let rows = query(modes, ">ts ");
    let subs: Vec<&str> = rows.iter().map(|r| r.1.as_str()).collect();
    assert_eq!(subs, ["ISO 8601, UTC", "Unix seconds", "Local date"]);
    assert!(rows[1].0.parse::<u64>().is_ok(), "{rows:?}");
    // fuzzy filter by the host on title + subtitle
    let (_h2, modes, _rx) = rig.build(&["stamp"]);
    let rows = query(modes, ">ts unix");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].1, "Unix seconds");
    // requests the plugin has no use for still end
    let (_h3, mut modes, _rx) = rig.build(&["stamp"]);
    let mut m = take(&mut modes, "stamp.stamp");
    let a = action(m.as_mut(), 9, "default", Some("iso"), &[]);
    assert!(
        matches!(a.as_slice(), [PluginMsg::Done { id: 9, .. }]),
        "{a:?}"
    );
    host.shutdown();
}

#[test]
fn todo_exec_python() {
    if !have("python3") {
        eprintln!("skip: no python3");
        return;
    }
    let rig = Rig::new(&["todo"]);
    let (_host, mut modes, _rx) = rig.build(&["todo"]);
    let mut m = take(&mut modes, "todo.todo");
    assert!(m.meta().preview);

    // empty list: no rows, the plugin's empty_text
    let (sink, rx) = Sink::pair(1, "todo.todo");
    m.query(
        &palette_core::modes::Query {
            id: 1,
            text: String::new(),
            submit: false,
            main: false,
        },
        sink,
    );
    let a = answers(&rx);
    assert!(
        matches!(&a[0], PluginMsg::Items { items, empty_text: Some(_), .. } if items.is_empty())
    );

    // global action without inputs -> prompt; with inputs -> stored, refresh, toast
    let a = action(m.as_mut(), 2, "add", None, &[]);
    let PluginMsg::Prompt {
        action: act, steps, ..
    } = &a[0]
    else {
        panic!("{a:?}")
    };
    assert_eq!(act, "add");
    assert_eq!(
        (steps[0].name.as_str(), steps[0].kind),
        ("text", StepKind::Text)
    );
    let a = action(m.as_mut(), 3, "add", None, &[("text", "buy milk")]);
    assert!(
        matches!(&a[0], PluginMsg::Effect { effect: Effect::Refresh { mode }, .. } if mode == "todo.todo")
    );
    assert!(matches!(&a[1], PluginMsg::Done { toast: Some(t), .. } if t == "added"));
    action(m.as_mut(), 4, "add", None, &[("text", "call mum")]);

    // preview of item "1": kv
    let (sink, rx) = Sink::pair(5, "todo.todo");
    m.preview("1", sink);
    let a = answers(&rx);
    let PluginMsg::Preview {
        item, format, kv, ..
    } = &a[0]
    else {
        panic!("{a:?}")
    };
    assert_eq!((item.as_str(), *format), ("1", PreviewFormat::Kv));
    assert_eq!(kv[0], ("state".to_string(), "open".to_string()));

    // row action by id, then Enter (= action "default")
    let a = action(m.as_mut(), 6, "toggle", Some("1"), &[]);
    assert!(matches!(a.last(), Some(PluginMsg::Done { toast: Some(t), .. }) if t == "done"));
    let a = action(m.as_mut(), 7, "default", Some("1"), &[]);
    assert!(
        matches!(&a[0], PluginMsg::Effect { effect: Effect::Copy { text, .. }, .. } if text == "buy milk")
    );
    assert!(matches!(
        &a[1],
        PluginMsg::Effect {
            effect: Effect::Hide,
            ..
        }
    ));

    // through the engine: the shortcut of a `confirm` action asks first; "y" + Enter sends it
    let (_host, modes, _rx) = rig.build(&["todo"]);
    let mut e = Engine::new(modes, None);
    e.show();
    e.set_text(">td call");
    assert!(e.settle(WAIT));
    assert_eq!(e.all_rows()[0].title, "call mum");
    e.key("ctrl+shift+d".parse::<PaletteKey>().unwrap());
    let View::Prompt(p) = e.model().view else {
        panic!("confirm prompt expected")
    };
    assert_eq!(p.label, "Delete this todo?");
    e.set_text("y");
    e.key("enter".parse::<PaletteKey>().unwrap());
    assert!(e.settle(WAIT));
    let left = std::fs::read_to_string(rig.paths.plugin_dirs("todo").data + "/todo.json").unwrap();
    assert!(
        left.contains("buy milk") && !left.contains("call mum"),
        "{left}"
    );
}
