//! `query [--mode m] [--json] <text>`: the engine without a UI (seam for tests and scripts). Builds
//! the built-in modes with the merged links from `palette.toml`, types the text, waits for the
//! answers (≤ 5 s) and prints every row: `--json` = one JSON array of `Row`s, else plain lines.
//! `--mode` takes a mode id or prefix: a prefixed mode is entered as `>p text` (a submit mode is
//! submitted); a prefix-less main mode (e.g. `search`) is queried alone as the main search.
//! Plugins are not loaded unless `--plugins` (declarative plugins only, nothing is started) or
//! `--plugins=all` (exec and bundled plugins run too; same 5 s answer limit).
//!
//! `magic palette query` runs `magic-palette query` (this), so the built-in modes are not linked
//! into `magic` (plan section 8: `magic` growth ≤ 1 MB). Owner: T1.8, moved in T5.2.

use std::io::Write;
use std::time::Duration;

use palette_core::engine::state::Engine;
use palette_core::host::{Host, HostConfig, registry};
use palette_core::manifest::Runtime;
use palette_core::model::Row;
use palette_core::modes::{Mode, Registry};
use palette_core::paths::Paths;
use palette_core::proto::{Contribute, PluginMsg};
use palette_core::settings::Settings;

const TIMEOUT: Duration = Duration::from_secs(5);

fn settings(paths: &Paths) -> Settings {
    match std::fs::read_to_string(paths.settings_file()) {
        Ok(text) => Settings::parse(&text).unwrap_or_else(|e| {
            eprintln!(
                "palette: {}: {e:#} (using defaults)",
                paths.settings_file().display()
            );
            Settings::new()
        }),
        Err(_) => Settings::new(),
    }
}

/// Plain text: `# section` lines, then `title  —  subtitle`.
pub fn plain(rows: &[Row]) -> String {
    let mut s = String::new();
    for r in rows {
        if let Some(sec) = &r.section {
            s.push_str(&format!("# {sec}\n"));
        }
        s.push_str(&r.title);
        if let Some(sub) = r.subtitle.as_deref().filter(|x| !x.is_empty()) {
            s.push_str("  —  ");
            s.push_str(sub);
        }
        s.push('\n');
    }
    s
}

/// Modes to load, text to type, whether to submit it.
pub type Plan = (Vec<Box<dyn Mode>>, String, bool);

/// Pick the modes and the text to type. `Err` = usage (exit 2).
pub fn plan(modes: Vec<Box<dyn Mode>>, mode: Option<&str>, text: &str) -> Result<Plan, String> {
    let Some(want) = mode else {
        return Ok((modes, text.to_string(), false));
    };
    let pos = modes.iter().position(|m| {
        m.meta().id == want || (!m.meta().prefix.is_empty() && m.meta().prefix == want)
    });
    let Some(pos) = pos else {
        let ids: Vec<String> = modes.iter().map(|m| m.meta().id.clone()).collect();
        return Err(format!("unknown mode {want:?} (modes: {})", ids.join(", ")));
    };
    let meta = modes[pos].meta().clone();
    if !meta.prefix.is_empty() {
        return Ok((modes, format!(">{} {text}", meta.prefix), meta.submit));
    }
    if !meta.main {
        return Err(format!(
            "mode {want:?} has no prefix and is not a main mode"
        ));
    }
    let only: Vec<Box<dyn Mode>> = modes
        .into_iter()
        .filter(|m| m.meta().id == meta.id)
        .collect();
    Ok((only, text.to_string(), false))
}

/// Which plugins `query` loads (O9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Plugins {
    /// Built-ins only.
    #[default]
    Off,
    /// Enabled declarative plugins; no process is started.
    Declarative,
    /// Every enabled plugin; exec and bundled ones run (answers limited to 5 s).
    All,
}

/// How long `--plugins=all` waits for every started plugin's `ready` (its `contribute` adds
/// link tools, engines and assistants, as in the daemon).
const READY_WAIT: Duration = Duration::from_secs(2);

/// Modes of the enabled plugins as `how` allows, the host that keeps their processes, and
/// (`All` only: every process plugin is started) the `ready.contribute` blocks that arrived
/// within [`READY_WAIT`].
pub fn plugin_modes(
    paths: &Paths,
    s: &Settings,
    how: Plugins,
    exe: Option<std::path::PathBuf>,
) -> (Host, Vec<Box<dyn Mode>>, Vec<Contribute>) {
    if how == Plugins::Off {
        return (Host::default(), Vec::new(), Vec::new());
    }
    let (mut enabled, errors) = registry::enabled(paths, &s.plugins.enabled);
    for e in &errors {
        eprintln!("palette: {}", e.message());
    }
    if how == Plugins::Declarative {
        enabled.retain(|e| e.manifest.runtime == Runtime::Declarative);
    }
    let mut cfg = HostConfig::new(paths.clone());
    cfg.bundled_exe = exe;
    // Only `ready` is read: other plugin events have no UI to go to.
    let (tx, rx) = std::sync::mpsc::channel();
    let (host, modes) = Host::build(&cfg, enabled, &tx);
    let modes = modes
        .into_iter()
        .filter(|m| s.mode_enabled(&m.meta().id))
        .collect();
    let mut contributes = Vec::new();
    if how == Plugins::All {
        let mut waiting = host.start_all();
        let end = std::time::Instant::now() + READY_WAIT;
        while !waiting.is_empty() {
            let left = end.saturating_duration_since(std::time::Instant::now());
            let Ok(a) = rx.recv_timeout(left) else { break };
            if let PluginMsg::Ready { contribute, .. } = a.msg {
                waiting.retain(|n| *n != a.mode);
                contributes.extend(contribute);
            }
        }
    }
    (host, modes, contributes)
}

/// Run a query; rows plus whether every answer arrived in time.
pub fn rows(
    modes: Vec<Box<dyn Mode>>,
    text: &str,
    links: &palette_core::modes::Links,
) -> (Vec<Row>, bool) {
    rows_within(modes, text, links, TIMEOUT)
}

/// [`rows`] with an explicit answer limit.
pub fn rows_within(
    modes: Vec<Box<dyn Mode>>,
    text: &str,
    links: &palette_core::modes::Links,
    timeout: Duration,
) -> (Vec<Row>, bool) {
    let mut e = Engine::new(modes, None);
    e.set_links(links);
    e.show();
    e.set_text(text);
    // Entering a submit mode with text already submits it; never press Enter here (it would run
    // the first row's action: `query` stays read-only).
    let ok = e.settle(timeout);
    (e.all_rows(), ok)
}

/// Exit code: 0 ok, 1 a mode did not answer in time, 2 usage (unknown mode).
pub fn run(mode: Option<&str>, json: bool, plugins: Plugins, text: &str) -> i32 {
    let paths = Paths::from_env();
    let s = settings(&paths);
    let (_host, extra, contributes) =
        plugin_modes(&paths, &s, plugins, std::env::current_exe().ok());
    let links = s.links(&contributes);
    let mut reg = Registry::new();
    palette_base::register(&mut reg, &paths, &s.base);
    let modes: Vec<Box<dyn Mode>> = reg
        .build(&paths, &links)
        .into_iter()
        .filter(|m| s.mode_enabled(&m.meta().id))
        .collect();
    let mut modes = modes;
    modes.extend(extra);
    let (modes, typed, _submit) = match plan(modes, mode, text) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("palette: {e}");
            return 2;
        }
    };
    let (rows, ok) = rows(modes, &typed, &links);
    let out = if json {
        serde_json::to_string(&rows).unwrap_or_default() + "\n"
    } else {
        plain(&rows)
    };
    let _ = std::io::stdout().write_all(out.as_bytes());
    if !ok {
        eprintln!(
            "palette: some modes did not answer within {}s",
            TIMEOUT.as_secs()
        );
        return 1;
    }
    0
}

/// `query [--mode m] [--json] [--plugins[=all]] [--] <text…>` after the word `query`.
pub fn parse_args(args: &[String]) -> Result<(Option<String>, bool, Plugins, String), String> {
    let (mut mode, mut json, mut text) = (None, false, Vec::new());
    let mut plugins = Plugins::Off;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" if text.is_empty() => json = true,
            "--plugins" | "--plugins=declarative" if text.is_empty() => {
                plugins = Plugins::Declarative
            }
            "--plugins=all" if text.is_empty() => plugins = Plugins::All,
            p if p.starts_with("--plugins=") && text.is_empty() => {
                return Err(format!("{p}: want --plugins or --plugins=all"));
            }
            "--mode" if text.is_empty() => {
                mode = Some(it.next().ok_or("--mode needs a mode id or prefix")?.clone())
            }
            "--" if text.is_empty() => text.extend(it.by_ref().cloned()),
            _ => text.push(a.clone()),
        }
    }
    Ok((mode, json, plugins, text.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plan palette-7 section 11: every prefix of the core built-ins, the base modes, the tool
    /// prefixes and the bundled kaihuman plugin is unique; kaihuman claims no reserved prefix.
    #[test]
    fn prefixes_unique_builtin_base_kaihuman() {
        use palette_core::modes::{RESERVED_PREFIXES, TOOL_PREFIXES};
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/kaihuman");
        let kh = palette_core::host::registry::load_manifest(&dir).expect("kaihuman manifest");
        let kh: Vec<(String, String)> = kh
            .modes
            .iter()
            .filter(|d| !d.prefix.is_empty())
            .map(|d| (format!("kaihuman.{}", d.id), d.prefix.clone()))
            .collect();
        assert!(!kh.is_empty());
        let mut all: Vec<(String, String)> = palette_base::metas()
            .into_iter()
            .filter(|m| !m.prefix.is_empty())
            .map(|m| (m.id, m.prefix))
            .chain(
                TOOL_PREFIXES
                    .iter()
                    .map(|p| (format!("tool {p}"), p.to_string())),
            )
            .chain(kh.iter().cloned())
            .collect();
        all.sort_by(|a, b| a.1.cmp(&b.1));
        for w in all.windows(2) {
            assert_ne!(w[0].1, w[1].1, "prefix clash: {:?} vs {:?}", w[0], w[1]);
        }
        for (id, p) in &kh {
            assert!(
                !RESERVED_PREFIXES.contains(&p.as_str()),
                "{id} >{p} is reserved"
            );
        }
        let net = palette_base::metas()
            .into_iter()
            .find(|m| m.id == "network");
        if let Some(m) = net {
            assert_eq!(m.prefix, "y");
        }
    }
    use palette_core::modes::{Links, ModeMeta, Query, Sink};
    use palette_core::proto::Item;

    struct M(ModeMeta);
    impl Mode for M {
        fn meta(&self) -> &ModeMeta {
            &self.0
        }
        fn query(&mut self, q: &Query, sink: Sink) {
            let t = if q.submit { "submitted" } else { "typed" };
            sink.items(vec![Item {
                subtitle: Some(format!("{} {}", self.0.id, q.text)),
                ..Item::new("x", format!("{t} {}", q.text))
            }]);
        }
    }

    fn m(id: &str, prefix: &str, main: bool, submit: bool) -> Box<dyn Mode> {
        Box::new(M(ModeMeta {
            id: id.into(),
            prefix: prefix.into(),
            title: id.into(),
            main,
            submit,
            ..ModeMeta::default()
        }))
    }

    fn modes() -> Vec<Box<dyn Mode>> {
        vec![
            m("search", "", true, false),
            m("symbols", "s", false, false),
            m("translate", "t", false, true),
            m("runner", "", false, false),
        ]
    }

    /// The built-in modes as `run` builds them (lane 0 moved most of them to `palette-base`).
    fn built(paths: &Paths, links: &Links) -> Vec<Box<dyn Mode>> {
        let mut reg = Registry::new();
        // `apps` lists the machine's .desktop files: keep the golden hermetic.
        let cfg = palette_core::settings::BaseCfg {
            disable: vec!["apps".into()],
        };
        palette_base::register(&mut reg, paths, &cfg);
        reg.build(paths, links)
    }

    /// Golden of `query --json` for fixed queries, recorded before the palette-base move
    /// (plan palette-7 lane 0 task 2). `UPDATE_GOLDEN=1` rewrites it.
    #[test]
    fn query_json_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = |d: &str| {
            let p = tmp.path().join(d);
            std::fs::create_dir_all(&p).unwrap();
            Some(p.to_string_lossy().into_owned())
        };
        let env = palette_core::paths::Env {
            home: dir("home"),
            config: dir("config"),
            data: dir("data"),
            state: dir("state"),
            cache: dir("cache"),
            runtime: dir("run"),
            uid: 0,
        };
        let paths = Paths::from(&env);
        let links = Settings::new().links(&[]);
        let mut got = String::new();
        for q in [
            "hello world",
            "5 km",
            "#ff8800",
            ">s arrow",
            ">k 2+3*4",
            ">a why is the sky blue",
        ] {
            let (rows, ok) = rows(built(&paths, &links), q, &links);
            assert!(ok, "{q}");
            got.push_str(&serde_json::to_string(&(q, rows)).unwrap());
            got.push('\n');
        }
        let file =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/query-golden.jsonl");
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            std::fs::write(&file, &got).unwrap();
        }
        assert_eq!(got, std::fs::read_to_string(&file).unwrap());
    }

    /// An installed plugin: `plugin.toml` + files, lock entry with the real sha256.
    fn install(paths: &Paths, name: &str, manifest: &str, files: &[(&str, &str)]) {
        use palette_core::host::{hash::dir_sha256, registry::LockEntry};
        let dir = paths.plugin_install("local", name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
        for (f, t) in files {
            std::fs::write(dir.join(f), t).unwrap();
        }
        let mut lock = registry::read_lock(paths).unwrap();
        lock.plugin.insert(
            registry::lock_key(name, "local"),
            LockEntry {
                url: "u".into(),
                commit: "0".repeat(40),
                sha256: dir_sha256(&dir).unwrap(),
            },
        );
        std::fs::create_dir_all(paths.lock_file().parent().unwrap()).unwrap();
        std::fs::write(paths.lock_file(), registry::lock_to_string(&lock)).unwrap();
    }

    fn temp_paths(tmp: &std::path::Path) -> Paths {
        let d = |n: &str| {
            let p = tmp.join(n);
            std::fs::create_dir_all(&p).unwrap();
            Some(p.to_string_lossy().into_owned())
        };
        Paths::from(&palette_core::paths::Env {
            home: d("home"),
            config: d("config"),
            data: d("data"),
            state: d("state"),
            cache: d("cache"),
            runtime: d("run"),
            uid: 0,
        })
    }

    const DECL: &str = "schema = 1\nprotocol = 1\nname = \"decl\"\nversion = \"1\"\nsummary = \"s\"\n\
        runtime = \"declarative\"\n[[mode]]\nid = \"d\"\nprefix = \"zd\"\ntitle = \"D\"\n\
        [[mode.item]]\ntitle = \"declared row\"\ncopy = \"c\"\n";
    // Never answers; touches a marker when started.
    const SLOW: &str = "schema = 1\nprotocol = 1\nname = \"slow\"\nversion = \"1\"\nsummary = \"s\"\n\
        runtime = \"exec\"\nexec = [\"sh\", \"main.sh\"]\n[[mode]]\nid = \"s\"\nprefix = \"zs\"\ntitle = \"S\"\n";

    fn plugin_fixture() -> (tempfile::TempDir, Paths, Settings) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = temp_paths(tmp.path());
        let marker = tmp.path().join("started");
        install(&paths, "decl", DECL, &[]);
        install(
            &paths,
            "slow",
            SLOW,
            &[(
                "main.sh",
                &format!("touch '{}'\nsleep 20\n", marker.display()),
            )],
        );
        let s = Settings::parse("[plugins]\nenabled = [\"decl\", \"slow\"]\n").unwrap();
        (tmp, paths, s)
    }

    #[test]
    fn query_plugins_declarative_only() {
        let (tmp, paths, s) = plugin_fixture();
        let links = s.links(&[]);
        let (_h, modes, _) = plugin_modes(&paths, &s, Plugins::Off, None);
        assert!(modes.is_empty());
        let (_h, modes, _) = plugin_modes(&paths, &s, Plugins::Declarative, None);
        let ids: Vec<_> = modes.iter().map(|m| m.meta().id.clone()).collect();
        assert_eq!(ids, ["decl.d"]);
        let (rows, ok) = rows_within(modes, ">zd ", &links, Duration::from_secs(2));
        assert!(ok);
        assert!(rows.iter().any(|r| r.title == "declared row"), "{rows:?}");
        // the exec plugin was never started
        std::thread::sleep(Duration::from_millis(200));
        assert!(!tmp.path().join("started").exists());
    }

    #[test]
    fn query_plugins_all_timeout() {
        let (tmp, paths, s) = plugin_fixture();
        let links = s.links(&[]);
        let (_h, modes, _) = plugin_modes(&paths, &s, Plugins::All, None);
        let ids: Vec<_> = modes.iter().map(|m| m.meta().id.clone()).collect();
        assert_eq!(ids, ["decl.d", "slow.s"]);
        let t = std::time::Instant::now();
        let (_rows, ok) = rows_within(modes, ">zs x", &links, Duration::from_millis(1500));
        // `--plugins=all` starts it at once: by the query its 3 s hello limit may have passed
        // (the mode then answers nothing); either way the query never hangs.
        assert!(
            !ok || _rows.iter().all(|r| r.note),
            "a silent plugin gives no rows: {_rows:?}"
        );
        assert!(t.elapsed() < Duration::from_secs(5) + READY_WAIT);
        assert!(tmp.path().join("started").exists(), "all runs exec plugins");
    }

    /// Parity M3/P19: a plugin's `ready.contribute` tools reach `query --plugins=all` (help rows
    /// and routing), as in the daemon.
    #[test]
    fn query_plugins_all_merges_contributed_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = temp_paths(tmp.path());
        let ready = r#"{"type":"ready","v":1,"contribute":{"tools":[{"name":"Logs","prefix":"zl","url":"https://logs.example.com/s?q={query}","description":"Search the logs"}]}}"#;
        install(
            &paths,
            "tooly",
            TOOLY,
            &[(
                "main.sh",
                &format!("read hello\necho '{ready}'\nsleep 20\n"),
            )],
        );
        let s = Settings::parse("[plugins]\nenabled = [\"tooly\"]\n").unwrap();
        let (_h, modes, c) = plugin_modes(&paths, &s, Plugins::All, None);
        assert_eq!(c.len(), 1, "{c:?}");
        let links = s.links(&c);
        let mut all = built(&paths, &links);
        all.extend(modes);
        let (rows, _) = rows_within(all, "?", &links, Duration::from_secs(2));
        assert!(
            rows.iter().any(|r| r.title.contains("zl  Logs")),
            "{rows:?}"
        );
        let (rows, _) = rows_within(
            built(&paths, &links),
            ">zl boom",
            &links,
            Duration::from_secs(2),
        );
        let json = serde_json::to_string(&rows).unwrap();
        assert!(json.contains("Logs “boom”"), "{json}");
    }

    const TOOLY: &str = "schema = 1\nprotocol = 1\nname = \"tooly\"\nversion = \"1\"\nsummary = \"s\"\n\
        runtime = \"exec\"\nexec = [\"sh\", \"main.sh\"]\n[[mode]]\nid = \"t\"\nprefix = \"zt\"\ntitle = \"T\"\n";

    #[test]
    fn query_args_plugins_flag() {
        let a = |v: &[&str]| parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&["x"]).unwrap().2, Plugins::Off);
        assert_eq!(a(&["--plugins", "x"]).unwrap().2, Plugins::Declarative);
        assert_eq!(a(&["--plugins=all", "x"]).unwrap().2, Plugins::All);
        assert!(a(&["--plugins=bogus"]).is_err());
    }

    #[test]
    fn palette_query_plan() {
        let (_, t, s) = plan(modes(), Some("symbols"), "arrow").unwrap();
        assert_eq!((t.as_str(), s), (">s arrow", false));
        let (_, t, s) = plan(modes(), Some("t"), "hallo").unwrap();
        assert_eq!((t.as_str(), s), (">t hallo", true));
        let (only, t, _) = plan(modes(), Some("search"), "x").unwrap();
        assert_eq!((only.len(), t.as_str()), (1, "x"));
        assert!(plan(modes(), Some("runner"), "x").is_err());
        assert!(
            plan(modes(), Some("nope"), "x")
                .err()
                .unwrap()
                .contains("modes: search, symbols")
        );
    }

    #[test]
    fn palette_query_rows_and_plain() {
        let (_, t, s) = plan(modes(), Some("t"), "hallo").unwrap();
        let _ = s;
        let (r, ok) = rows(modes(), &t, &Links::default());
        assert!(ok);
        assert_eq!(r[0].title, "submitted hallo");
        let (r, _) = rows(modes(), ">s up", &Links::default());
        assert_eq!(plain(&r), "# symbols\ntyped up  —  symbols up\n");
    }
}
