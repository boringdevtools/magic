//! Mode `web_search` (prefix `sr`): ask the web through `magic search`. Old searches that hold the
//! typed words come first, so nothing is searched twice; then the question as a new search. Enter
//! opens the windows with the answer, the pages and Claude; the preview shows the answer.

use std::path::{Path, PathBuf};

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Badge, Effect, Item, ItemAction, PreviewFormat, Tone};
use serde_json::Value;

use super::{TIMEOUT, find_magic, run};

const NO_MAGIC: &str = "the magic binary was not found (set MAGIC_PALETTE_MAGIC_BIN)";
const MOST: usize = 40;

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

/// Rows for what `magic search list --json` says, and the typed text as a new question.
pub fn rows(list: &str, query: &str) -> Result<Vec<Item>, String> {
    let all: Value = serde_json::from_str(list).map_err(|_| "magic search: no list".to_owned())?;
    let query = query.trim();
    let same = |q: &str| q.to_lowercase() == query.to_lowercase();
    let mut known = false;
    let mut out: Vec<Item> = Vec::new();
    for v in all.as_array().into_iter().flatten().take(MOST) {
        let (name, question) = (text(v, "name"), text(v, "question"));
        known |= same(question);
        let sources = v["sources"].as_u64().unwrap_or(0);
        let open = text(v, "status") == "open";
        out.push(Item {
            subtitle: Some(format!("{} · {sources} sources", text(v, "date"))),
            section: Some("Searches".into()),
            score: Some(0.0),
            preview: true,
            ephemeral: true,
            copy: Some(text(v, "answer").to_owned()).filter(|a| !a.is_empty()),
            badge: open.then(|| Badge {
                text: "open".into(),
                tone: Tone::Warn,
            }),
            actions: vec![ItemAction {
                id: "delete".into(),
                title: "Delete this search".into(),
                confirm: Some(format!("Delete {question:?}?")),
                destructive: true,
                ..ItemAction::default()
            }],
            ..Item::new(format!("old:{name}"), question)
        });
    }
    // A word or two may still be on the way to an old one; Enter there must not search.
    if !query.is_empty() && !known {
        out.push(Item {
            subtitle: Some("Ask the search engines and Claude".into()),
            section: Some("New".into()),
            score: Some(0.0),
            ephemeral: true,
            ..Item::new(format!("new:{query}"), format!("Search: {query}"))
        });
    }
    Ok(out)
}

/// The answer and the names of its sources, without the rest of the file.
pub fn preview(file: &str) -> String {
    let body = match file
        .strip_prefix("---\n")
        .and_then(|t| t.split_once("\n---\n"))
    {
        Some((_, body)) => body,
        None => file,
    };
    let body = body.split("\n## Searches").next().unwrap_or(body).trim();
    // Headings without a text.
    let mut out: Vec<&str> = Vec::new();
    for l in body.lines().filter(|l| !l.trim_start().starts_with("> ")) {
        if l.starts_with("## ") {
            while out
                .last()
                .is_some_and(|l| l.trim().is_empty() || l.starts_with("## "))
            {
                out.pop();
            }
            if !out.is_empty() {
                out.push("");
            }
        }
        out.push(l);
    }
    while out
        .last()
        .is_some_and(|l| l.trim().is_empty() || l.starts_with("## "))
    {
        out.pop();
    }
    if out.is_empty() {
        return "No answer yet.".into();
    }
    out.join("\n")
}

struct Search {
    meta: ModeMeta,
    /// Tests only; normally `find_magic()` per query.
    bin: Option<PathBuf>,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Search {
        meta: ctx.meta,
        bin: None,
    })
}

impl Search {
    fn bin(&self) -> Option<PathBuf> {
        self.bin.clone().or_else(find_magic)
    }
}

fn ask(bin: &Path, args: &[&str]) -> Result<String, String> {
    let out = run(bin, args, &[], TIMEOUT)?;
    if out.code == 0 {
        return Ok(out.stdout);
    }
    let line = out.stderr.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or("magic search failed");
    Err(line.strip_prefix("magic: ").unwrap_or(line).to_owned())
}

impl Mode for Search {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let Some(bin) = self.bin() else {
            return sink.error(NO_MAGIC);
        };
        let text = q.text.clone();
        std::thread::spawn(move || {
            let mut args = vec!["search", "list", "--json", "--"];
            args.extend(text.split_whitespace());
            match ask(&bin, &args).and_then(|list| rows(&list, &text)) {
                Err(e) => sink.error(e),
                Ok(r) if r.is_empty() => sink.empty("Type a question"),
                Ok(r) => sink.items(r),
            }
        });
    }

    fn preview(&mut self, item: &str, sink: Sink) {
        let (Some(name), Some(bin)) = (item.strip_prefix("old:"), self.bin()) else {
            return sink.done(None);
        };
        let (item, name) = (item.to_owned(), name.to_owned());
        std::thread::spawn(
            move || match ask(&bin, &["search", "show", "--text", "--", &name]) {
                Err(e) => sink.error(e),
                Ok(t) => sink.preview(&item, None, PreviewFormat::Md, preview(&t), Vec::new()),
            },
        );
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let item = a.item.as_deref().unwrap_or_default();
        let Some(bin) = self.bin() else {
            return sink.error(NO_MAGIC);
        };
        let program = bin.display().to_string();
        let args: Vec<&str> = match (item.split_once(':'), a.action.as_str()) {
            (Some(("old", name)), "delete") => {
                let name = name.to_owned();
                std::thread::spawn(move || {
                    match ask(&bin, &["search", "rm", "--yes", "--", &name]) {
                        Err(e) => sink.error(e),
                        Ok(_) => sink.done(Some("Deleted".into())),
                    }
                });
                return;
            }
            (Some(("old", name)), _) => vec!["search", "open", "--", name],
            (Some(("new", words)), _) => vec!["search", "ask", "--window", "--", words],
            _ => return sink.error("not a search"),
        };
        let argv = std::iter::once(program.as_str()).chain(args);
        sink.effect(Effect::Hide);
        sink.effect(Effect::RunBackground {
            argv: argv.map(str::to_owned).collect(),
            notify: true,
        });
        sink.done(None);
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

    const LIST: &str = r#"[{"name":"rust","question":"What is Rust?","date":"2026-12-29","status":"done","sources":2,"answer":"A language [1]."},
        {"name":"rust-2","question":"Is Rust fast?","date":"2026-12-28","status":"open","sources":0,"answer":""}]"#;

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

    #[test]
    fn old_ones_then_the_new_one() {
        let r = rows(LIST, "rust").unwrap();
        let ids: Vec<&str> = r.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["old:rust", "old:rust-2", "new:rust"]);
        assert_eq!(r[0].subtitle.as_deref(), Some("2026-12-29 · 2 sources"));
        assert!(r[0].badge.is_none() && r[1].badge.is_some());
        assert!(r[1].copy.is_none());
        assert_eq!(rows(LIST, "").unwrap().len(), 2);
        // Asked already.
        assert_eq!(rows(LIST, "what is rust?").unwrap().len(), 2);
        assert!(rows("x", "").is_err());
    }

    #[test]
    fn the_preview_is_the_answer() {
        let file = "---\nquestion: q\n---\n\n## Answer\n\nYes [1].\n\n## Unsure\n\n## Sources\n\n1. [A](https://a.com)\n   > quote\n\n## Searches\n\n- x\n";
        assert_eq!(
            preview(file),
            "## Answer\n\nYes [1].\n\n## Sources\n\n1. [A](https://a.com)"
        );
        let none = "---\nquestion: q\n---\n\n## Answer\n\n## Unsure\n\n## Sources\n\n## Searches\n";
        assert_eq!(preview(none), "No answer yet.");
    }

    #[test]
    fn it_asks_magic() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("log");
        let bin = fake_bin(
            d.path(),
            &format!(
                "echo \"$*\" >> '{}'\ncase \"$2\" in list) echo '[]';; show) echo '## Answer';; rm) echo 'magic: no search' >&2; exit 1;; esac",
                log.display()
            ),
        );
        let mut m = Search {
            meta: ModeMeta::default(),
            bin: Some(bin.clone()),
        };
        let (sink, rx) = Sink::pair(1, "web_search");
        let q = Query {
            text: "how fast".into(),
            ..Query::default()
        };
        m.query(&q, sink);
        assert!(matches!(&drain(&rx)[0], PluginMsg::Items { items, .. } if items.len() == 1));
        let mut act = |action: &str, item: &str| {
            let (sink, rx) = Sink::pair(2, "web_search");
            let req = ActionReq {
                id: 2,
                action: action.into(),
                item: Some(item.into()),
                ..ActionReq::default()
            };
            m.action(&req, sink);
            drain(&rx)
        };
        let new = act("default", "new:how fast; rm -rf x");
        assert!(new.iter().any(
            |m| matches!(m, PluginMsg::Effect { effect: Effect::RunBackground { argv, .. }, .. }
            if argv[1..] == ["search", "ask", "--window", "--", "how fast; rm -rf x"])
        ));
        let old = act("default", "old:rust");
        assert!(old.iter().any(
            |m| matches!(m, PluginMsg::Effect { effect: Effect::RunBackground { argv, .. }, .. }
            if argv[1..] == ["search", "open", "--", "rust"])
        ));
        assert!(
            matches!(act("delete", "old:rust").last(), Some(PluginMsg::Error { message, .. }) if message == "no search")
        );
        assert!(matches!(
            act("default", "x").last(),
            Some(PluginMsg::Error { .. })
        ));
        let said = std::fs::read_to_string(log).unwrap();
        assert_eq!(
            said,
            "search list --json -- how fast\nsearch rm --yes -- rust\n"
        );
    }
}
