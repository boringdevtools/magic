//! `magic teach` (`tch`): short tool pages for agents (auth, local values, tasks, gotchas).
//! Plan: docs/plans/teach-3-plan.md (decisions: teach-2-eval.md). `show` starts no process and
//! uses no network. Exit codes: 0 ok, 1 error, 2 usage, 3 no such doc, 4 integrity.
mod args;
mod doc;
pub(crate) mod git;
mod guide;
mod helpparse;
pub(crate) mod index;
mod market;
mod new;
mod openapi;
mod overlay;
mod paths;
mod render;
pub(crate) mod store;
mod trust;
mod types;

use std::fmt;

use std::path::{Path, PathBuf};

use anyhow::Result;

use self::args::{Action, USAGE};
use self::paths::Paths;
use self::trust::ProjectOverlay;
use self::types::{Doc, Issue, Level, Meta, Overlay, Section};

/// An error with its own exit code; `run` prints `teach: <msg>` and exits with `code`.
#[derive(Debug)]
pub struct Coded {
    pub code: i32,
    pub msg: String,
}

impl fmt::Display for Coded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Coded {}

pub fn coded(code: i32, msg: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(Coded {
        code,
        msg: msg.into(),
    })
}

pub fn run(args: Vec<String>) -> Result<()> {
    let res = dispatch(&args);
    if let Err(e) = &res
        && let Some(c) = e.downcast_ref::<Coded>()
    {
        if !c.msg.is_empty() {
            eprintln!("teach: {c}");
        }
        std::process::exit(c.code);
    }
    res
}

/// The line `teach agent` prints (teach-2-eval.md section 5).
const AGENT_LINE: &str = "Before using an unfamiliar CLI or API, run \"magic teach <tool>\" once; exit 3 = no doc, use --help. To write a doc: \"magic teach guide\".";

fn dispatch(argv: &[String]) -> Result<()> {
    let action = match args::parse(argv) {
        Ok(a) => a,
        Err(m) => {
            if !argv.is_empty() {
                eprintln!("teach: {}", store::escape_controls(&m));
            }
            eprint!("{USAGE}");
            return Err(coded(2, ""));
        }
    };
    let paths = Paths::from_env();
    match action {
        Action::Help => {
            print!("{USAGE}");
            Ok(())
        }
        Action::Agent => {
            println!("{AGENT_LINE}");
            Ok(())
        }
        Action::Guide => {
            print!("{}", guide::render());
            Ok(())
        }
        Action::List => list(&paths),
        Action::Lint(f) => lint(f.as_deref(), &paths),
        Action::Trust { revoke } => trust::run(revoke, &paths),
        Action::Show {
            tool,
            market,
            section,
        } => show(&tool, market.as_deref(), section, &paths),
        Action::NewFromHelp { tool, depth } => {
            println!("{}", new::from_help(&tool, depth, &paths)?.display());
            Ok(())
        }
        Action::Search(q) => market::search(&q, &paths),
        Action::MarketAdd {
            url,
            name,
            git_ref,
            yes,
        } => market::market_add(&url, name.as_deref(), git_ref.as_deref(), yes, &paths),
        Action::MarketList => market::market_list(&paths),
        Action::MarketRemove(n) => market::market_remove(&n, &paths),
        Action::Install { spec, yes } => market::install(&spec, yes, &paths),
        Action::Update { tool, yes } => market::update(tool.as_deref(), yes, &paths),
        Action::Remove(spec) => market::remove(&spec, &paths),
        Action::Index(dir) => market::write_index(dir.as_deref()),
        Action::NewFromOpenapi { tool, file, tag } => {
            let p = new::from_openapi(&tool, &file, tag.as_deref(), &paths)?;
            println!("{}", p.display());
            Ok(())
        }
    }
}

/// Prints `<file>: error|warning: <msg>` lines; `true` when one is an error.
fn report(file: &Path, issues: &[Issue], warnings: bool) -> bool {
    let mut bad = false;
    for i in issues {
        match i.level {
            Level::Error => {
                bad = true;
                eprintln!("{}: error: {}", file.display(), i.msg);
            }
            Level::Warning if warnings => eprintln!("{}: warning: {}", file.display(), i.msg),
            Level::Warning => {}
        }
    }
    bad
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn list(paths: &Paths) -> Result<()> {
    let mut rows: Vec<(String, String, PathBuf)> = store::list(paths)
        .into_iter()
        .map(|(n, p)| (n, "local".to_string(), p))
        .collect();
    rows.extend(store::list_installed(paths));
    rows.sort_by_key(|(n, s, _)| (n.clone(), s != "local"));
    for (name, source, path) in rows {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let summary = doc::parse(&text)
            .map(|d| store::escape_controls(&d.summary))
            .unwrap_or_default();
        println!("{name}\t{source}\t{summary}");
    }
    Ok(())
}

/// Lints an overlay file against `resolve(tool)` (local or installed doc); without any doc only
/// the shape is checked, with one warning.
fn lint_overlay(file: &Path, text: &str, paths: &Paths) -> Vec<Issue> {
    let tool = stem(file);
    let doc = match store::resolve(&tool, None, paths) {
        Ok(Some(r)) => match doc::parse(&r.text) {
            Ok(d) => Some(d),
            Err(_) => {
                return vec![Issue::error(format!(
                    "no valid doc `{tool}` to check the overlay against"
                ))];
            }
        },
        Ok(None) => None,
        Err(e) => return vec![Issue::error(e.to_string())],
    };
    let (res, note) = match &doc {
        Some(d) => (overlay::parse(text, d), None),
        None => (
            overlay::parse_shape(text),
            Some(Issue::warning(format!(
                "no doc {} found; checked shape only",
                store::escape_controls(&tool)
            ))),
        ),
    };
    match res {
        Ok((_, mut w)) => {
            w.extend(note);
            w
        }
        Err(e) => vec![Issue::error(e.to_string())],
    }
}

fn lint(file: Option<&Path>, paths: &Paths) -> Result<()> {
    let mut bad = false;
    let mut one = |f: &Path, is_overlay: bool| match store::read_opt(f) {
        Ok(Some(text)) => {
            let issues = if is_overlay {
                lint_overlay(f, &text, paths)
            } else {
                doc::lint(&text, &stem(f))
            };
            bad |= report(f, &issues, true);
        }
        Ok(None) => {
            eprintln!("{}: error: no such file", f.display());
            bad = true;
        }
        Err(e) => {
            eprintln!("{}: error: {e}", f.display());
            bad = true;
        }
    };
    match file {
        Some(f) => {
            let overlay = f
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|d| d == "overlays");
            one(f, overlay);
        }
        None => {
            for (_, f) in store::list(paths) {
                one(&f, false);
            }
            for (_, f) in store::list_overlays(paths) {
                one(&f, true);
            }
        }
    }
    if bad { Err(coded(1, "")) } else { Ok(()) }
}

fn show(tool: &str, market: Option<&str>, section: Option<Section>, paths: &Paths) -> Result<()> {
    let Some(res) = store::resolve(tool, market, paths)? else {
        let names: Vec<String> = store::list(paths).into_iter().map(|(n, _)| n).collect();
        let near = store::near(tool, &names);
        if !near.is_empty() {
            eprintln!("near: {}", near.join(", "));
        }
        let tool = store::escape_controls(tool);
        eprintln!("no teach doc for {tool}: use {tool} --help");
        return Err(coded(3, ""));
    };
    if report(&res.path, &doc::lint(&res.text, tool), false) {
        return Err(coded(1, ""));
    }
    let doc: Doc =
        doc::parse(&res.text).map_err(|e| coded(1, format!("{}: {e}", res.path.display())))?;
    if let Some(s) = section
        && !render::section_allowed(doc.kind, s)
    {
        return Err(coded(
            2,
            format!("section not available for a {} doc", doc.kind.as_str()),
        ));
    }

    let user_path = paths.user_overlay(tool);
    let user = match store::read_opt(&user_path)? {
        Some(text) => Some(load_overlay(&user_path, &text, &doc)?),
        None => None,
    };
    let mut market_overlays = Vec::new();
    for (market, path, text) in store::installed_overlays(paths, tool)? {
        match overlay::parse(&text, &doc) {
            Ok((o, warnings)) => {
                report(&path, &warnings, true);
                market_overlays.push((market, o));
            }
            Err(e) => {
                eprintln!(
                    "{}: error: {}",
                    path.display(),
                    store::escape_controls(&e.to_string())
                );
                eprintln!(
                    "teach: run \"magic teach remove {}@{}\" or update the marketplace",
                    store::escape_controls(tool),
                    store::escape_controls(&market)
                );
                return Err(coded(1, ""));
            }
        }
    }
    let markets: Vec<(String, &Overlay)> = market_overlays
        .iter()
        .map(|(m, o)| (m.clone(), o))
        .collect();
    let mut untrusted = None;
    let project = match trust::project_overlay(&std::env::current_dir()?, tool, paths)? {
        ProjectOverlay::Absent => None,
        ProjectOverlay::Untrusted(p) => {
            untrusted = Some(p);
            None
        }
        ProjectOverlay::Trusted(p, text) => Some(load_overlay(&p, &text, &doc)?),
    };

    let merged = overlay::merge(&doc, &markets, user.as_ref(), project.as_ref());
    let meta = Meta {
        source: res.source,
        user_overlay_path: user_path,
        untrusted,
    };
    print!("{}", render::render(&merged, &meta, section));
    Ok(())
}

/// Parses an overlay; warnings go to stderr, a rule violation is exit 1.
fn load_overlay(path: &Path, text: &str, doc: &Doc) -> Result<Overlay> {
    match overlay::parse(text, doc) {
        Ok((o, warnings)) => {
            report(path, &warnings, true);
            Ok(o)
        }
        Err(e) => {
            eprintln!("{}: error: {e}", path.display());
            Err(coded(1, ""))
        }
    }
}
