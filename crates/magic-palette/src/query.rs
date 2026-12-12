//! `query [--mode m] [--json] <text>`: the engine without a UI (seam for tests and scripts). Builds
//! the built-in modes with the merged links from `palette.toml`, types the text, waits for the
//! answers (≤ 5 s) and prints every row: `--json` = one JSON array of `Row`s, else plain lines.
//! `--mode` takes a mode id or prefix: a prefixed mode is entered as `>p text` (a submit mode is
//! submitted); a prefix-less main mode (e.g. `search`) is queried alone as the main search.
//! Plugins are not loaded here (built-ins only).
//!
//! `magic palette query` runs `magic-palette query` (this), so the built-in modes are not linked
//! into `magic` (plan section 8: `magic` growth ≤ 1 MB). Owner: T1.8, moved in T5.2.

use std::io::Write;
use std::time::Duration;

use palette_core::engine::state::Engine;
use palette_core::model::Row;
use palette_core::modes::{Mode, Registry};
use palette_core::paths::Paths;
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

/// Run a query; rows plus whether every answer arrived in time.
pub fn rows(
    modes: Vec<Box<dyn Mode>>,
    text: &str,
    links: &palette_core::modes::Links,
) -> (Vec<Row>, bool) {
    let mut e = Engine::new(modes, None);
    e.set_links(links);
    e.show();
    e.set_text(text);
    // Entering a submit mode with text already submits it; never press Enter here (it would run
    // the first row's action: `query` stays read-only).
    let ok = e.settle(TIMEOUT);
    (e.all_rows(), ok)
}

/// Exit code: 0 ok, 1 a mode did not answer in time, 2 usage (unknown mode).
pub fn run(mode: Option<&str>, json: bool, text: &str) -> i32 {
    let paths = Paths::from_env();
    let s = settings(&paths);
    let links = s.links(&[]);
    let mut reg = Registry::new();
    palette_base::register(&mut reg, &paths, &s.base);
    let modes: Vec<Box<dyn Mode>> = reg
        .build(&paths, &links)
        .into_iter()
        .filter(|m| s.mode_enabled(&m.meta().id))
        .collect();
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

/// `query [--mode m] [--json] [--] <text…>` after the word `query`.
pub fn parse_args(args: &[String]) -> Result<(Option<String>, bool, String), String> {
    let (mut mode, mut json, mut text) = (None, false, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" if text.is_empty() => json = true,
            "--mode" if text.is_empty() => {
                mode = Some(it.next().ok_or("--mode needs a mode id or prefix")?.clone())
            }
            "--" if text.is_empty() => text.extend(it.by_ref().cloned()),
            _ => text.push(a.clone()),
        }
    }
    Ok((mode, json, text.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;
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
