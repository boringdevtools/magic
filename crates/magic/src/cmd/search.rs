//! `magic search`: several search engines at the same time, the answer by Claude Code with a
//! checked quote for each claim, and every search kept as a small file in a private git
//! repository. Plan: `docs/plans/search-plan.md`.

mod account;
mod app;
mod claude;
pub(super) mod config;
mod engines;
mod html;
mod net;
mod note;
mod results;
mod run;
mod serve;
mod store;
mod view;
mod window;

use anyhow::{Context, Result, bail};
use app::{App, Wish};
use clap::{Args, Parser, Subcommand};
use config::Config;
use engines::{Engine, Keys};
use results::{Results, Stage};
use std::io::IsTerminal;
use std::time::{Duration, Instant, SystemTime};
use store::{Entry, Store};

const TOOL: &str = "magic search";

/// What an answer lacks.
const WRONG: i32 = 4;

#[derive(Parser)]
#[command(
    name = "magic search",
    about = "Search the web with several engines, get an answer with checked sources, find it again",
    args_conflicts_with_subcommands = true,
    after_help = "Config: $XDG_CONFIG_HOME/magic/search.toml (`magic search config --init`).\nKeys: EXA_API_KEY, FIRECRAWL_API_KEY, TAVILY_API_KEY, or in the ee file `search`; all optional.\nExit: 0 ok, 1 error, 2 usage, 4 an answer with mistakes."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Sub>,
    #[command(flatten)]
    ask: Ask,
}

#[derive(Args)]
struct Ask {
    /// The question
    words: Vec<String>,
    /// Open it as a page, with Claude beside it; without a question an empty one
    #[arg(short, long)]
    window: bool,
    /// Only find and read pages
    #[arg(long, conflicts_with = "window")]
    no_answer: bool,
    /// Search anew, also if you asked the same before
    #[arg(long)]
    again: bool,
    /// A word to find it by (more than once is fine)
    #[arg(long, value_name = "WORD")]
    tag: Vec<String>,
    /// Ask only these: claude, exa, firecrawl, tavily, github, stackexchange, hackernews, arxiv
    #[arg(long, value_delimiter = ',', value_parser = engine)]
    engines: Vec<Engine>,
}

#[derive(Subcommand)]
enum Sub {
    /// The same as without a word, also for a question that begins with `list` and the like
    Ask(Ask),
    /// Old searches, newest first; with words only those that hold them all
    List {
        words: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Open the page of a search: the last one without a name
    Open { name: Option<String> },
    /// One search: its window in this terminal, or its text
    Show {
        name: Option<String>,
        /// Print the text
        #[arg(long)]
        text: bool,
        #[arg(long, hide = true)]
        window: bool,
        #[arg(long, hide = true)]
        search: bool,
    },
    /// Search again for the same question, or read one page: the pages join the list
    More {
        name: String,
        #[arg(required = true, value_name = "WORDS|ADDRESS")]
        words: Vec<String>,
    },
    /// Look for each quote of an answer in the text of its page
    Check { name: String },
    #[command(hide = true)]
    Claude { name: String },
    #[command(hide = true)]
    Serve,
    /// Delete a search
    Rm {
        name: String,
        #[arg(short, long)]
        yes: bool,
    },
    /// Keep the searches in a private repository on GitHub, such as `searches`
    Init {
        #[arg(default_value = "searches")]
        repo: String,
        /// Create it without a question
        #[arg(short, long)]
        yes: bool,
    },
    /// Fetch and send the searches now; it also happens by itself
    Sync {
        #[arg(short, long, hide = true)]
        quiet: bool,
    },
    /// The settings, the Claude account and which engines have a key; --init writes a commented file
    Config {
        #[arg(long)]
        init: bool,
    },
}

fn engine(name: &str) -> Result<Engine, String> {
    Engine::parse(name).ok_or_else(|| format!("one of {}", Engine::names()))
}

fn config() -> (std::path::PathBuf, Config) {
    let xdg = std::env::var("XDG_CONFIG_HOME").ok();
    let path = config::path(xdg.as_deref(), &palette_core::fx::home());
    let c = config::load(&path);
    (path, c)
}

/// Without a key the engines answer too, only not as often: nothing here ends a search.
fn keys(c: &Config) -> Keys {
    let all = [Engine::Exa, Engine::Firecrawl, Engine::Tavily];
    if all.iter().all(|e| Keys::default().get(*e).is_some()) || !super::env::has_secret(&c.keys) {
        return Keys::default();
    }
    match super::env::read_secret(&c.keys) {
        Ok(text) => Keys::read(&String::from_utf8_lossy(&text)),
        Err(e) => {
            eprintln!("{TOOL}: searching without keys: {}", e.msg);
            Keys::default()
        }
    }
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = Cli::parse_from(std::iter::once(TOOL.to_owned()).chain(args));
    let store = Store::from_env();
    match cli.cmd {
        None if cli.ask.words.is_empty() && !cli.ask.window => list(&store, "", false),
        None => ask(&store, &cli.ask),
        Some(Sub::Ask(a)) => ask(&store, &a),
        Some(Sub::List { words, json }) => list(&store, &words.join(" "), json),
        Some(Sub::Open { name }) => {
            let e = named(&store, name)?;
            window::open(&e.slug, false)
        }
        Some(Sub::Show {
            name,
            text,
            window,
            search,
        }) => {
            let e = named(&store, name)?;
            if text || !std::io::stdout().is_terminal() {
                print!("{}", e.text);
                return Ok(());
            }
            show(&store, &e, window, search)
        }
        Some(Sub::More { name, words }) => more(&store, &name, &words),
        Some(Sub::Check { name }) => check(&store, &name),
        Some(Sub::Claude { name }) => {
            let r = window::claude(&store, &store.find(&name)?, &config().1);
            sync_later();
            r
        }
        Some(Sub::Serve) => serve::run(store),
        Some(Sub::Rm { name, yes }) => {
            let e = store.find(&name)?;
            if !yes && !super::config::ask(&format!("Delete {:?}?", e.note.question)) {
                super::common::usage_error(TOOL, "nothing deleted; --yes deletes it");
            }
            store.remove(&e)?;
            sync_later();
            Ok(())
        }
        Some(Sub::Init { repo, yes }) => init(&store, &repo, yes),
        Some(Sub::Sync { quiet }) => match store.sync() {
            Ok(None) if store.origin().is_none() && !quiet => {
                println!("only on this computer\n  see: magic search init");
                Ok(())
            }
            Ok(None) => Ok(()),
            Ok(Some(why)) => bail!("not sent: {why}"),
            Err(e) => Err(e),
        },
        Some(Sub::Config { init }) => show_config(init),
    }
}

fn named(store: &Store, name: Option<String>) -> Result<Entry> {
    match name {
        Some(n) => store.find(&n),
        None => {
            let last = store.list().into_iter().next();
            last.context("no search yet\n  try: magic search \"your question\"")
        }
    }
}

/// In a process of its own: the window may close, and the answer does not wait for GitHub.
fn sync_later() {
    let store = Store::from_env();
    if store.origin().is_none() {
        return;
    }
    if let Ok(own) = std::env::current_exe() {
        let argv = [
            own.display().to_string(),
            "search".into(),
            "sync".into(),
            "--quiet".into(),
        ];
        _ = palette_core::fx::spawn_detached(&argv, None);
    }
}

fn ask(store: &Store, a: &Ask) -> Result<()> {
    let question = note::line(&a.words.join(" "));
    if question.is_empty() && a.window {
        return window::open("", false);
    }
    if question.is_empty() {
        super::common::usage_error(TOOL, "what do you want to know?");
    }
    let c = config().1;
    store.sweep(c.keep_days);
    let before = if a.again {
        None
    } else {
        store.asked(&question)
    };
    if a.window {
        if !window::desktop() {
            bail!("there is no desktop here for the windows: leave out --window");
        }
        let (e, fresh) = match before {
            Some(e) => {
                let fresh = e.note.answer.is_empty();
                (e, fresh)
            }
            None => (create(store, &question, &a.tag, &c)?, true),
        };
        return window::open(&e.slug, fresh);
    }
    let mut made = false;
    let e = match before {
        Some(e) if !e.note.answer.is_empty() && !a.no_answer => {
            eprintln!("asked on {}; --again searches anew\n", e.note.date);
            return print_answer(store, &e);
        }
        Some(e) => e,
        None => {
            made = true;
            create(store, &question, &a.tag, &c)?
        }
    };
    let who = if a.engines.is_empty() {
        engines::choose(&c.engines, c.extra, &question)
    } else {
        a.engines.clone()
    };
    let told = Told::default();
    let account = account::of(store, &e, &c);
    run::search(
        store,
        &e.slug,
        &question,
        &who,
        &run::With {
            keys: &keys(&c),
            config: &c,
            account: &account,
        },
        &|r| told.say(r),
    )?;
    let r = store.results(&e.slug);
    if r.found.is_empty() {
        if made {
            store.remove(&e)?;
        }
        bail!("no engine found anything: {}", r.runs_line());
    }
    if a.no_answer {
        print!("{}", r.list(&store.cache_of(&e.slug)));
        println!("\nsearch: {}", e.slug);
        return Ok(());
    }
    eprintln!("Claude reads the pages …");
    let said = account
        .and_then(|a| claude::answer_alone(store, &e, &c, &a))
        .map_err(|why| anyhow::anyhow!("Claude: {why}\n  the pages: magic search show {}", e.slug));
    let e = store.find(&e.slug)?;
    if e.note.answer.is_empty() {
        let said = said?;
        bail!("Claude wrote no answer. It said: {said}");
    }
    print_answer(store, &e)?;
    sync_later();
    Ok(())
}

/// With the account of the moment: the profile may change while the windows open.
fn create(store: &Store, question: &str, tags: &[String], c: &Config) -> Result<Entry> {
    let e = store.create(question, tags)?;
    // What is wrong with the account is said where Claude is needed.
    _ = account::of(store, &e, c);
    store.find(&e.slug)
}

/// Says each new state once.
#[derive(Default)]
struct Told(std::sync::Mutex<String>);

impl Told {
    fn say(&self, r: &Results) {
        let line = match r.stage {
            Stage::Searching => r.runs_line(),
            _ => {
                let read = r.found.iter().filter(|f| f.chars.is_some()).count();
                format!("{} · {read} pages read", r.runs_line())
            }
        };
        let Ok(mut last) = self.0.lock() else { return };
        // Not a line per page where nobody watches it.
        if *last != line && (std::io::stderr().is_terminal() || r.stage == Stage::Ready) {
            let up = if last.is_empty() || !std::io::stderr().is_terminal() {
                ""
            } else {
                "\x1b[1A\x1b[2K"
            };
            let short: String = line.chars().take(78).collect();
            eprintln!("{up}{short}");
            *last = line;
        }
    }
}

fn print_answer(store: &Store, e: &Entry) -> Result<()> {
    println!("{}\n", e.note.answer);
    if !e.note.unsure.is_empty() {
        println!("Unsure\n{}\n", e.note.unsure);
    }
    let report = store.check(e, false);
    for s in &e.note.sources {
        let ok = if report.proven.contains(&s.n) {
            " ✓"
        } else {
            ""
        };
        println!("[{}] {}{ok}\n    {}", s.n, s.title, s.url);
    }
    println!("\nmagic search open {}", e.slug);
    Ok(())
}

fn list(store: &Store, words: &str, json: bool) -> Result<()> {
    let all = store.matching(words);
    if json {
        let all: Vec<_> = all
            .iter()
            .map(|e| {
                serde_json::json!({
                    "name": e.slug, "question": e.note.question, "date": e.note.date,
                    "status": e.note.status, "account": e.note.account, "tags": e.note.tags, "answer": e.note.answer,
                    "sources": e.note.sources.len(), "file": store.path(e),
                })
            })
            .collect();
        println!("{}", serde_json::Value::from(all));
    } else if all.is_empty() {
        println!(
            "{}",
            if words.is_empty() {
                "no search yet\n  try: magic search \"your question\""
            } else {
                "nothing found"
            }
        );
    } else {
        for e in &all {
            let open = if e.note.status == "open" {
                " (open)"
            } else {
                ""
            };
            println!(
                "{}  {}{open}\n            {}",
                e.note.date, e.note.question, e.slug
            );
        }
    }
    if store.origin().is_some() && store.stale() {
        sync_later();
    }
    Ok(())
}

fn more(store: &Store, name: &str, words: &[String]) -> Result<()> {
    let e = store.find(name)?;
    let words = words.join(" ");
    let before: Vec<u32> = store.results(&e.slug).found.iter().map(|f| f.id).collect();
    if words.starts_with("https://") || words.starts_with("http://") {
        let id = run::fetch(store, &e.slug, words.trim())?;
        let file = store.cache_of(&e.slug).join(results::page_file(id));
        println!("read: {}", file.display());
        return Ok(());
    }
    let c = config().1;
    let who = engines::choose(&c.engines, c.extra, &words);
    // The cache may be gone.
    store.update(&e.slug, |r| r.question.clone_from(&e.note.question))?;
    run::search(
        store,
        &e.slug,
        &words,
        &who,
        &run::With {
            keys: &keys(&c),
            config: &c,
            account: &account::of(store, &e, &c),
        },
        &|_| {},
    )?;
    let mut r = store.results(&e.slug);
    println!("{}\n", r.runs_line());
    r.found.retain(|f| !before.contains(&f.id));
    if r.found.is_empty() {
        println!("no new page");
    } else {
        print!("{}", r.list(&store.cache_of(&e.slug)));
    }
    Ok(())
}

fn check(store: &Store, name: &str) -> Result<()> {
    let e = store.find(name)?;
    let report = store.check(&e, true);
    for l in &report.notes {
        println!("note: {l}");
    }
    if report.problems.is_empty() {
        store.edit(&e.slug, |t| note::set_status(t, "done"))?;
        println!("ok: {} quotes are on their pages", report.proven.len());
        return Ok(());
    }
    for l in &report.problems {
        println!("{l}");
    }
    store.edit(&e.slug, |t| note::set_status(t, "open"))?;
    std::process::exit(WRONG);
}

const README: &str = "# My searches\n\nKept by `magic search`: one file per search, with the answer and its sources.\n";

fn init(store: &Store, repo: &str, yes: bool) -> Result<()> {
    if let Some(url) = store.origin() {
        println!("already kept in {url}");
    } else {
        let url = super::config::address(TOOL, "searches", repo, yes)?;
        store.ensure()?;
        store.repo().git(&["remote", "add", "origin", &url])?;
        // Also a repository that was made just now has one then.
        if let Some(why) = store.sync()? {
            store.repo().git(&["remote", "remove", "origin"])?;
            bail!("{why}");
        }
        let readme = store.dir.join("README.md");
        if !readme.exists() {
            std::fs::write(readme, README)?;
        }
        println!("kept in {url}");
    }
    match store.sync()? {
        Some(why) => bail!("not sent: {why}"),
        None => Ok(()),
    }
}

fn show_config(init: bool) -> Result<()> {
    let (path, c) = config();
    if init {
        if path.exists() {
            bail!("{} is there already", path.display());
        }
        super::teach::store::write_atomic(&path, config::TEMPLATE.as_bytes(), None)?;
        println!("wrote {}", path.display());
        return Ok(());
    }
    let keys = keys(&c);
    println!("{}", path.display());
    println!(
        "results {}, pages {}, keep_days {}",
        c.results, c.pages, c.keep_days
    );
    match account::now(&c) {
        Ok(a) => {
            println!("Claude account for a new search: {}, by {}", a.text(), a.by);
            if let Some(who) = a.signed_in() {
                println!("  {who}");
            }
        }
        Err(why) => println!("Claude account: {why}"),
    }
    for e in engines::ALL {
        let on = if c.engines.contains(&e) { "on " } else { "   " };
        let how = match e.key() {
            Some(k) if keys.get(e).is_some() => format!("with {k}"),
            Some(k) => format!("without an account, up to a limit (key: {k})"),
            None if e == Engine::Claude => "Claude Code's own web search".into(),
            None => "no key needed; asked when the question is for it".into(),
        };
        println!("{on} {:<14} {how}", e.name());
    }
    Ok(())
}

/// For `magic doctor`; `None` if nobody uses it yet.
pub struct Facts {
    pub claude: bool,
    /// The account of a new search, or what is wrong with it.
    pub account: Result<String, String>,
    pub pdf: bool,
    pub origin: Option<String>,
    pub searches: usize,
}

pub(super) fn facts() -> Option<Facts> {
    let store = Store::from_env();
    let searches = store.list().len();
    (searches > 0).then(|| Facts {
        claude: super::common::have("claude"),
        account: account::now(&config().1).map(|a| a.text()),
        pdf: super::common::have("pdftotext"),
        origin: store.origin(),
        searches,
    })
}

// --- the window ---

/// What a key in the window or a click on the page asked for.
fn write(store: &Store, slug: &str, was: &str, text: String) -> Result<()> {
    // Claude may have written meanwhile: then the user sees that text first.
    store.edit(slug, |now| if now == was { text } else { now.to_owned() })
}

fn drop_page(store: &Store, slug: &str, url: &str) -> Result<()> {
    store.update(slug, |r| {
        if let Some(f) = r.find_mut(url) {
            f.dropped = true;
        }
    })
}

/// The files as they were read last.
#[derive(Debug, Default, PartialEq, Clone, Copy)]
struct Seen(Option<SystemTime>, Option<SystemTime>);

fn show(store: &Store, e: &Entry, window: bool, search: bool) -> Result<()> {
    let _lock = if window {
        let lock = window::hold_pages()?;
        if lock.is_none() {
            bail!("the window is there already");
        }
        lock
    } else {
        None
    };
    let c = config().1;
    // It may ask for the passphrase, so before the window is drawn.
    let keys = keys(&c);
    let account = account::of(store, e, &c);
    let slug = e.slug.as_str();
    window::title(&e.note.question);
    let mut tty = crate::tui::Tty::open()?;
    let done = std::thread::scope(|scope| {
        let mut app = App::default();
        let look = |words: String| {
            let (c, keys, account) = (&c, &keys, &account);
            scope.spawn(move || {
                let who = engines::choose(&c.engines, c.extra, &words);
                run::search(
                    store,
                    slug,
                    &words,
                    &who,
                    &run::With {
                        keys,
                        config: c,
                        account,
                    },
                    &|_| {},
                )
            })
        };
        let mut searching = search.then(|| look(e.note.question.clone()));
        let mut seen = Seen::default();
        let mut looked: Option<Instant> = None;
        loop {
            if looked.is_none_or(|l| l.elapsed() > Duration::from_millis(200)) {
                looked = Some(Instant::now());
                let time = |p: std::path::PathBuf| p.metadata().and_then(|m| m.modified()).ok();
                let now = Seen(
                    time(store.path(e)),
                    time(store.cache_of(slug).join("results.json")),
                );
                if now != seen {
                    // Deleted, here or on another computer.
                    let Ok(e) = store.find(slug) else {
                        return Ok(());
                    };
                    seen = now;
                    let report = store.check(&e, false);
                    app.take(e.text, store.results(slug), report);
                }
                if searching.as_ref().is_some_and(|s| s.is_finished())
                    && let Some(Ok(Err(e))) = searching.take().map(|s| s.join())
                {
                    app.msg = format!("{e:#}");
                }
                if window && window::replaced(slug) {
                    return Ok(());
                }
            }
            tty.paint(|f, pal| view::draw(f, &mut app, pal))?;
            if !ratatui::crossterm::event::poll(Duration::from_millis(200))? {
                continue;
            }
            let Some(k) = crate::tui::read_key()? else {
                continue;
            };
            let wish = app.key(k);
            let result: Result<()> = match wish {
                Wish::Nothing => Ok(()),
                Wish::Quit => return Ok(()),
                Wish::Open(url) => {
                    palette_core::fx::open::open_url(&url).map_err(anyhow::Error::msg)
                }
                Wish::Write(text) => write(store, slug, &app.text, text),
                Wish::Drop(url) => drop_page(store, slug, &url),
                Wish::Search(_) if searching.is_some() => {
                    app.msg = "one search at a time: this one is not done yet".into();
                    Ok(())
                }
                Wish::Search(words) => {
                    searching = Some(look(words));
                    app.msg = "searching; then a tells Claude to use the new pages".into();
                    Ok(())
                }
                Wish::Ask(message) => {
                    app.msg = "told Claude".into();
                    window::ask(slug, &message)
                }
            };
            if let Err(e) = result {
                app.msg = format!("{e:#}");
            }
            looked = None;
        }
    });
    drop(tty);
    sync_later();
    done
}
