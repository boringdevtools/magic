//! The page of the searches: a server for this computer only (`cmd/page.rs`). It shows what the windows show
//! (`window::current`), also what Claude and the engines write meanwhile, and lets the user go to other searches.

use super::app::{AGAIN, App, Wish};
use super::engines::{self, url_encode};
use super::results::{Stage, host, key as same_page};
use super::store::{Entry, Store};
use super::{account, note, run as engine, window};
use crate::cmd::page::{self, Api, Door, Files, No, Server};
use anyhow::{Context, Result};
use serde_json::{Value as Json, json};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// Without a page. The engines and Claude need less.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// So long one question for news waits.
const WAIT: Duration = Duration::from_secs(20);

/// Results that somebody still writes.
const YOUNG: Duration = Duration::from_secs(45);

const PAGE: Files = &[
    (
        "/",
        "text/html; charset=utf-8",
        include_str!("page/index.html"),
    ),
    (
        "/app.css",
        "text/css; charset=utf-8",
        include_str!("page/app.css"),
    ),
    (
        "/app.js",
        "text/javascript; charset=utf-8",
        include_str!("page/app.js"),
    ),
    (
        "/text.js",
        "text/javascript; charset=utf-8",
        include_str!("page/text.js"),
    ),
    ("/icon.svg", "image/svg+xml", include_str!("page/icon.svg")),
];

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a page is open: it always has one question for news on its way.
#[derive(Default)]
struct Watch {
    now: AtomicUsize,
    last: Mutex<Option<Instant>>,
}

impl Watch {
    fn there(&self) -> bool {
        // Between two questions, or while it is loaded again.
        let short = |t: Instant| t.elapsed() < Duration::from_millis(700);
        self.now.load(Ordering::SeqCst) > 0 || lock(&self.last).is_some_and(short)
    }
}

struct Serve {
    store: Store,
    watch: Watch,
    /// Searches whose engines are at work.
    busy: Mutex<Vec<String>>,
    /// What went wrong, and in which search.
    problem: Mutex<Option<(String, String)>>,
    /// When something was changed that other computers do not have yet.
    changed: Mutex<Option<Instant>>,
}

struct Shared(Arc<Serve>);

pub fn run(store: Store) -> Result<()> {
    // Two may start at the same time; the other one does what is to do.
    let Some(_lock) = window::hold_pages()? else {
        return Ok(());
    };
    let serve = Arc::new(Serve::new(store));
    let server = Server::bind(Shared(serve.clone()), PAGE, 0)?;
    let door = server.door();
    let it = serve.clone();
    std::thread::spawn(move || it.look_after(&door));
    server.run(Some(IDLE)).context("the server stopped")?;
    if lock(&serve.changed).is_some() {
        super::sync_later();
    }
    Ok(())
}

impl Serve {
    fn new(store: Store) -> Serve {
        Serve {
            store,
            watch: Watch::default(),
            busy: Mutex::default(),
            problem: Mutex::default(),
            changed: Mutex::default(),
        }
    }

    /// Takes the orders of `magic search open` and opens the window if there is none.
    fn look_after(self: &Arc<Self>, door: &Door) {
        let mut opened: Option<Instant> = None;
        let mut watched = None;
        let mut wanted = false;
        loop {
            let asks = self.watch.now.load(Ordering::SeqCst) > 0;
            if asks {
                (wanted, opened) = (false, None);
                watched = watched.or_else(window::hold_watched);
            } else if !self.watch.there() {
                watched = None;
            }
            if let Some(o) = window::order() {
                if o.search
                    && let Ok(e) = self.store.find(&o.name)
                {
                    _ = self.ask_engines(&e.slug, e.note.question.clone());
                }
                // A page that was closed a moment ago is no page: who has ordered waits for the next one.
                if !asks {
                    watched = None;
                    wanted = true;
                }
                window::order_taken();
            }
            // A browser that starts may take its time.
            let starts = opened.is_some_and(|t| t.elapsed() < Duration::from_secs(8));
            if wanted && !self.watch.there() {
                wanted = false;
                if !starts && page::open(&door.url("")) {
                    opened = Some(Instant::now());
                }
            }
            let old = |t: Instant| t.elapsed() > Duration::from_secs(30);
            if lock(&self.changed).take_if(|t| old(*t)).is_some() {
                super::sync_later();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn ask_engines(self: &Arc<Self>, slug: &str, words: String) -> Result<(), No> {
        {
            let mut busy = lock(&self.busy);
            if busy.iter().any(|b| b == slug) {
                return Err(No::Bad(
                    "one search at a time: this one is not done yet".into(),
                ));
            }
            busy.push(slug.to_owned());
        }
        *lock(&self.problem) = None;
        let (it, slug) = (self.clone(), slug.to_owned());
        std::thread::spawn(move || {
            let c = super::config().1;
            let keys = super::keys(&c);
            let done = it.store.find(&slug).and_then(|e| {
                let with = engine::With {
                    keys: &keys,
                    config: &c,
                    account: &account::of(&it.store, &e, &c),
                };
                let who = engines::choose(&c.engines, c.extra, &words);
                engine::search(&it.store, &slug, &words, &who, &with, &|_| {})
            });
            if let Err(e) = done {
                *lock(&it.problem) = Some((slug.clone(), format!("{e:#}")));
            }
            lock(&it.busy).retain(|b| *b != slug);
            it.touched();
        });
        Ok(())
    }

    fn touched(&self) {
        lock(&self.changed).get_or_insert_with(Instant::now);
    }

    fn entry(&self) -> Result<Entry, No> {
        let name = window::current().filter(|n| !n.is_empty());
        let name = name.ok_or_else(|| No::Bad("no search is open".into()))?;
        self.store.find(&name).map_err(bad)
    }

    fn app(&self, e: &Entry) -> App {
        let mut app = App::default();
        let report = self.store.check(e, false);
        app.take(e.text.clone(), self.store.results(&e.slug), report);
        app
    }

    /// With the page that the user means; only what is in the list.
    fn at(&self, body: &Json) -> Result<(Entry, App), No> {
        let e = self.entry()?;
        // The page may be behind for a moment.
        if body["name"].as_str().is_some_and(|n| n != e.slug) {
            return Err(No::Changed);
        }
        let mut app = self.app(&e);
        if !app.select(body["url"].as_str().unwrap_or_default()) {
            return Err(No::Changed);
        }
        Ok((e, app))
    }

    /// Everything the page shows of one search.
    fn all(&self, e: &Entry) -> Json {
        let app = self.app(e);
        let (n, r) = (&app.note, &app.results);
        let sources: Vec<Json> = n
            .sources
            .iter()
            .map(|s| {
                json!({
                    "n": s.n, "title": s.title, "url": s.url, "host": host(&s.url), "by": s.by,
                    "kept": s.kept, "quote": s.quote, "proven": app.report.proven.contains(&s.n),
                })
            })
            .collect();
        let listed: Vec<String> = n.sources.iter().map(|s| same_page(&s.url)).collect();
        let found: Vec<Json> = r
            .found
            .iter()
            .filter(|f| !f.dropped && !listed.contains(&same_page(&f.url)))
            .map(|f| {
                let text: String = note::line(&f.text).chars().take(280).collect();
                json!({
                    "title": f.title, "url": f.url, "host": host(&f.url), "by": f.by.join(", "),
                    "text": text, "read": f.chars.is_some(), "problem": f.problem,
                })
            })
            .collect();
        let last = r.runs.last().map(|l| l.words.as_str());
        let runs: Vec<Json> = r
            .runs
            .iter()
            .filter(|x| Some(x.words.as_str()) == last)
            .map(|x| json!({ "engine": x.engine, "count": x.count, "problem": x.problem, "ms": x.ms }))
            .collect();
        let busy = lock(&self.busy).contains(&e.slug);
        // Claude searches in a process of its own, and that one may have ended in the middle.
        let file = self.store.cache_of(&e.slug).join("results.json");
        let age = file.metadata().and_then(|m| m.modified()).ok();
        let age = age.and_then(|t| t.elapsed().ok());
        let busy = busy || age.is_some_and(|a| a < YOUNG);
        let stage = match r.stage {
            Stage::Searching if busy => "searching",
            Stage::Reading if busy => "reading",
            _ => "ready",
        };
        let problem = lock(&self.problem).clone();
        json!({
            "name": e.slug, "question": n.question, "date": n.date, "status": n.status,
            "account": n.account, "tags": n.tags, "answer": n.answer, "unsure": n.unsure,
            "sources": sources, "found": found, "searches": n.searches, "stage": stage,
            "runs": runs, "words": last,
            "read": r.found.iter().filter(|f| f.chars.is_some()).count(),
            "problem": problem.filter(|p| p.0 == e.slug).map(|p| p.1),
            "claude": window::claude_is(&e.slug), "file": self.store.path(e),
        })
    }

    /// Waits until the page is behind.
    fn news(&self, seen: &str, gone: &dyn Fn() -> bool) -> Json {
        let end = Instant::now() + WAIT;
        let time = |p: std::path::PathBuf| p.metadata().and_then(|m| m.modified()).ok();
        let mut before = None;
        let mut entry: Option<Entry> = None;
        // What no file says; it is enough to ask once a second.
        let mut looked: Option<Instant> = None;
        let mut rest = (false, false);
        loop {
            let name = window::current();
            let files = entry.as_ref().map_or([None; 2], |e| {
                let results = self.store.cache_of(&e.slug).join("results.json");
                [time(self.store.path(e)), time(results)]
            });
            if looked.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                looked = Some(Instant::now());
                let young = |t: SystemTime| t.elapsed().is_ok_and(|a| a < YOUNG);
                rest = (
                    name.as_deref().is_some_and(window::claude_is),
                    files[1].is_some_and(young),
                );
            }
            let failed = lock(&self.problem).clone();
            let now = Some((name.clone(), files, lock(&self.busy).len(), rest, failed));
            if before != now {
                let found = name.filter(|n| !n.is_empty());
                entry = found.and_then(|n| self.store.find(&n).ok());
                let all = entry.as_ref().map_or(Json::Null, |e| self.all(e));
                let mut h = DefaultHasher::new();
                all.to_string().hash(&mut h);
                let version = format!("{:x}", h.finish());
                if version != seen {
                    return json!({ "version": version, "search": all });
                }
                before = now;
            }
            if gone() || Instant::now() > end {
                return json!({ "version": seen });
            }
            std::thread::sleep(Duration::from_millis(120));
        }
    }

    fn list(&self, words: &str) -> Json {
        let row = |e: &Entry| {
            let text: String = note::line(&e.note.answer).chars().take(160).collect();
            json!({
                "name": e.slug, "question": e.note.question, "date": e.note.date,
                "status": e.note.status, "account": e.note.account, "tags": e.note.tags,
                "sources": e.note.sources.len(), "text": text,
            })
        };
        let all = self.store.matching(words);
        let shown: Vec<Json> = all.iter().take(200).map(row).collect();
        json!({ "searches": shown, "count": all.len(), "now": window::current() })
    }

    /// The text of a page, with the quote marked in it.
    fn read(&self, body: &Json) -> Result<Json, No> {
        let (e, app) = self.at(body)?;
        let url = body["url"].as_str().unwrap_or_default();
        let source = |s: &&note::Source| same_page(&s.url) == same_page(url);
        let quote = app.note.sources.iter().find(source);
        let quote = quote.map_or("", |s| s.quote.as_str());
        let texts = self.store.texts(&e.slug, url, true);
        let (text, whole) = match &texts.page {
            // The title, the address and a blank line come first.
            Some(t) => (t.splitn(4, '\n').nth(3).unwrap_or_default(), true),
            None => (texts.engine.as_str(), false),
        };
        let parts = note::marked(quote, text);
        let problem = self.store.results(&e.slug);
        let problem = problem.find(url).and_then(|f| f.problem.clone());
        Ok(json!({ "parts": parts, "whole": whole, "problem": problem }))
    }

    fn go(self: &Arc<Self>, name: String, search: bool) {
        // The page has it before the windows are done.
        _ = window::show(&name);
        let it = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = window::open(&name, search) {
                *lock(&it.problem) = Some((name, format!("{e:#}")));
            }
        });
    }

    fn wish(self: &Arc<Self>, e: &Entry, app: &App, wish: Wish) -> Result<Json, No> {
        let ok = json!({});
        let done = match wish {
            Wish::Nothing | Wish::Quit => {
                return Err(No::Bad(if app.msg.is_empty() {
                    "nothing to do".into()
                } else {
                    app.msg.clone()
                }));
            }
            Wish::Open(url) => show_page(&url),
            Wish::Write(text) => super::write(&self.store, &e.slug, &app.text, text),
            Wish::Drop(url) => super::drop_page(&self.store, &e.slug, &url),
            Wish::Search(words) => return self.ask_engines(&e.slug, words).map(|()| ok),
            Wish::Ask(message) => window::tell(&e.slug, &message).map(|()| {
                self.go(e.slug.clone(), false);
            }),
        };
        self.touched();
        done.map(|()| ok).map_err(bad)
    }
}

/// In the browser profile of the desktop where there is one.
fn show_page(url: &str) -> Result<()> {
    if magic_sys::cospace::detect()
        && let Some(cospace) = page::cospace()
        && palette_core::fx::open::is_openable_url(url)
    {
        let argv = [
            cospace.display().to_string(),
            "browser".into(),
            url.to_owned(),
        ];
        return palette_core::fx::spawn_detached(&argv, None).map_err(anyhow::Error::msg);
    }
    palette_core::fx::open::open_url(url).map_err(anyhow::Error::msg)
}

fn bad(e: anyhow::Error) -> No {
    No::Bad(format!("{e:#}"))
}

impl Api for Shared {
    fn call(&self, path: &str, body: Json, gone: &dyn Fn() -> bool) -> Option<Result<Json, No>> {
        let it = &self.0;
        let text = |k: &str| note::line(body[k].as_str().unwrap_or_default());
        let needs = |k: &str| match text(k) {
            t if t.is_empty() => Err(No::Bad(format!("no {k}"))),
            t => Ok(t),
        };
        let ok = json!({});
        let here = || it.entry().map(|e| (it.app(&e), e));
        Some(match path {
            "/api/news" => {
                it.watch.now.fetch_add(1, Ordering::SeqCst);
                let news = it.news(&text("seen"), gone);
                *lock(&it.watch.last) = Some(Instant::now());
                it.watch.now.fetch_sub(1, Ordering::SeqCst);
                Ok(news)
            }
            "/api/list" => Ok(it.list(&text("words"))),
            "/api/read" => it.read(&body),
            "/api/open" => it.at(&body).and_then(|(e, a)| it.wish(&e, &a, a.open())),
            "/api/keep" => it.at(&body).and_then(|(e, a)| it.wish(&e, &a, a.keep())),
            "/api/drop" => it.at(&body).and_then(|(e, mut a)| {
                let wish = a.drop();
                it.wish(&e, &a, wish)
            }),
            "/api/more" => needs("words")
                .and_then(|w| here().and_then(|(a, e)| it.wish(&e, &a, Wish::Search(w)))),
            "/api/again" => here().and_then(|(a, e)| it.wish(&e, &a, Wish::Ask(AGAIN.into()))),
            "/api/deep" => here().and_then(|(a, e)| {
                let deep = format!("/deep-research {}", e.note.question);
                it.wish(&e, &a, Wish::Ask(deep))
            }),
            "/api/ask" => {
                needs("words").and_then(|w| here().and_then(|(a, e)| it.wish(&e, &a, Wish::Ask(w))))
            }
            "/api/google" => here().and_then(|(a, e)| {
                let url = format!(
                    "https://www.google.com/search?q={}",
                    url_encode(&e.note.question)
                );
                it.wish(&e, &a, Wish::Open(url))
            }),
            "/api/go" => it.store.find(&text("name")).map_err(bad).map(|e| {
                it.go(e.slug, false);
                ok
            }),
            "/api/new" => needs("words").and_then(|w| {
                let before = it.store.asked(&w);
                let fresh = before.as_ref().is_none_or(|e| e.note.answer.is_empty());
                let e = match before {
                    Some(e) => e,
                    None => super::create(&it.store, &w, &[], &super::config().1).map_err(bad)?,
                };
                it.go(e.slug, fresh);
                Ok(ok)
            }),
            "/api/remove" => it.store.find(&text("name")).map_err(bad).and_then(|e| {
                it.store.remove(&e).map_err(bad)?;
                if window::current().as_deref() == Some(&e.slug) {
                    window::show("").map_err(bad)?;
                }
                it.touched();
                Ok(ok)
            }),
            "/api/close" => window::show("").map(|()| ok).map_err(bad),
            _ => return None,
        })
    }
}
