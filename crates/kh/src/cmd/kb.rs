//! `kh kb`: raw notes, the four lists, set-up, search. Owner: C2 (docs/plans/kh-cli-plan.md).

use palette_kaihuman::error::KhError;
use palette_kaihuman::formats::kb::{KB_SKILL_VERSION, KbDir, Scaffold, SetupStatus, VERSION_FILE};
use palette_kaihuman::ops;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Add a raw note to .kh/raw (text from stdin without arguments)
    Add {
        /// Note text
        text: Vec<String>,
        /// Title (default: the first line)
        #[arg(long)]
        title: Option<String>,
        /// Tag (repeatable; default `general`)
        #[arg(long = "tag")]
        tags: Vec<String>,
    },
    /// List raw (inbox), wiki, processed or journal pages
    List {
        /// raw | wiki | processed | journal
        folder: String,
    },
    /// Print a page by name (filename, with or without .md, or path)
    Cat { name: String },
    /// Search the knowledge base (.kh/search.kb.json, else a scan of the wiki)
    Find {
        words: Vec<String>,
        /// At most this many hits
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Install or update skills, scaffold and the CLAUDE.md / AGENTS.md section
    Setup {
        /// Write nothing; exit 6 when files are missing or outdated
        #[arg(long)]
        check: bool,
    },
}

/// Words joined by spaces, else stdin (when it is not a terminal); empty is a usage error.
pub fn text_arg(cx: &Ctx, words: &[String]) -> Result<String, KhError> {
    if !words.is_empty() {
        return Ok(words.join(" "));
    }
    if cx.stdin_is_tty() {
        return Err(KhError::Usage(
            "no text: pass it as arguments or on stdin".into(),
        ));
    }
    let text = std::io::read_to_string(std::io::stdin())?;
    if text.trim().is_empty() {
        return Err(KhError::Usage("no text: stdin is empty".into()));
    }
    Ok(text)
}

fn kb(name: &str) -> &'static str {
    match name {
        "ingest" => include_str!("../../assets/skills/kb/kb-ingest.md"),
        "index" => include_str!("../../assets/skills/kb/kb-index.md"),
        "lint" => include_str!("../../assets/skills/kb/kb-lint.md"),
        "ask" => include_str!("../../assets/skills/kb/kb-ask.md"),
        "session" => include_str!("../../assets/skills/kb/kb-session.md"),
        "digest" => include_str!("../../assets/skills/kb/kb-digest.md"),
        _ => include_str!("../../assets/skills/kb/kb-agent-capture.md"),
    }
}

/// Everything `kb setup` writes (REF `getScaffoldFiles`).
fn scaffold() -> Scaffold {
    let ideas = include_str!("../../assets/skills/kh-ideas/SKILL.md");
    let s = |a: &str, b: &str| (a.to_string(), b.to_string());
    let mut skills = vec![s(VERSION_FILE, KB_SKILL_VERSION)];
    for (name, key) in [
        ("kb-ingest", "ingest"),
        ("kb-index", "index"),
        ("kb-lint", "lint"),
        ("kb-ask", "ask"),
        ("kb-session", "session"),
        ("kb-digest", "digest"),
        ("kb-agent-capture", "capture"),
    ] {
        skills.push(s(&format!(".claude/commands/{name}.md"), kb(key)));
    }
    skills.push(s(".agents/skills/kh-ideas/SKILL.md", ideas));
    skills.push(s(".claude/skills/kh-ideas/SKILL.md", ideas));
    Scaffold {
        version: KB_SKILL_VERSION.to_string(),
        data: vec![
            s(
                ".kh/schema.md",
                include_str!("../../assets/skills/kb/schema.md"),
            ),
            s(
                ".kh/index.kb.md",
                include_str!("../../assets/skills/kb/index.kb.md"),
            ),
            s(".kh/log.md", include_str!("../../assets/skills/kb/log.md")),
            s(".kh/raw/.gitkeep", ""),
            s(".kh/journal/.gitkeep", ""),
            s(".kh/wiki/.gitkeep", ""),
            s(".kh/ideas/.gitkeep", ""),
        ],
        skills,
        agent_section: include_str!("../../assets/skills/kb/claude-section.md").to_string(),
    }
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::Add { text, title, tags } => {
            let text = text_arg(cx, &text)?;
            cx.out
                .outcome(&ops::kb::add(&op, title.as_deref(), &text, &tags)?);
        }
        Verb::List { folder } => {
            let dir = KbDir::parse(&folder).ok_or_else(|| {
                KhError::Usage(format!(
                    "{folder:?}: expected raw, wiki, processed or journal"
                ))
            })?;
            cx.out.list(&ops::kb::list(&op, dir)?, &["path", "size"]);
        }
        Verb::Cat { name } => {
            let (path, content) = ops::kb::cat(&op, &name)?;
            cx.out
                .object(&serde_json::json!({"kind": "kb.page", "path": path, "content": content}));
        }
        Verb::Find { words, limit } => {
            let hits = ops::kb::find(&op, &words.join(" "), limit)?;
            cx.out.list(&hits, &["path", "title", "type", "score"]);
        }
        Verb::Setup { check } => {
            let s = ops::kb::setup(&op, &scaffold(), check)?;
            cx.out.outcome(&s.outcome);
            if check && s.status != SetupStatus::Current {
                return Err(KhError::Invalid(format!(
                    "{} file(s) missing or outdated: run `kh kb setup`",
                    s.files.len()
                )));
            }
        }
    }
    Ok(())
}
