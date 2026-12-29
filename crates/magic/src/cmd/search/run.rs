//! One round of a search: all engines at the same time, then the best pages, all into the cache.

use super::account::Account;
use super::config::Config;
use super::engines::{self, Engine, Keys, Setup};
use super::results::{Hit, Results, Run, Stage};
use super::store::{self, Store};
use super::{claude, net, note};
use anyhow::Result;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const PAGE: Duration = Duration::from_secs(12);

/// What the engines need.
pub struct With<'a> {
    pub keys: &'a Keys,
    pub config: &'a Config,
    pub account: &'a Result<Account, String>,
}

/// `say` hears after each step how it stands.
pub fn search(
    store: &Store,
    slug: &str,
    words: &str,
    who: &[Engine],
    with: &With<'_>,
    say: &(dyn Fn(&Results) + Sync),
) -> Result<()> {
    let (keys, c, account) = (with.keys, with.config, with.account);
    let words = note::line(words);
    let done = store.update(slug, |r| {
        r.stage = Stage::Searching;
        r.runs.retain(|run| run.words != words);
        r.runs.extend(who.iter().map(|e| Run {
            engine: e.name().into(),
            words: words.clone(),
            ..Run::default()
        }));
        r.clone()
    })?;
    say(&done);
    let start = Instant::now();
    let (send, answers) = mpsc::channel::<(Engine, Result<Vec<Hit>, String>, u64)>();
    std::thread::scope(|scope| -> Result<()> {
        for e in who {
            let (send, words) = (send.clone(), &words);
            scope.spawn(move || {
                let setup = Setup {
                    keys,
                    results: c.results,
                    claude: &|| Ok(claude::command(account.as_ref().map_err(Clone::clone)?)),
                    model: &c.search_model,
                };
                let found = engines::search(*e, words, &setup);
                _ = send.send((*e, found, start.elapsed().as_millis() as u64));
            });
        }
        drop(send);
        let mut open = who.to_vec();
        for (e, found, ms) in &answers {
            let now = store.update(slug, |r| {
                let run = r
                    .runs
                    .iter_mut()
                    .rfind(|x| x.engine == e.name() && x.words == words);
                if let Some(run) = run {
                    run.ms = ms;
                    match &found {
                        Ok(hits) => run.count = Some(hits.len()),
                        Err(p) => run.problem = Some(p.clone()),
                    }
                }
                if let Ok(hits) = &found {
                    r.merge(e.name(), hits);
                }
                r.clone()
            })?;
            say(&now);
            open.retain(|o| *o != e);
            // Claude takes longest: read what the others found meanwhile.
            if open == [Engine::Claude] {
                read(store, slug, c.pages as usize, say)?;
            }
        }
        read(store, slug, c.pages as usize, say)
    })?;
    let done = store.update(slug, |r| {
        r.stage = Stage::Ready;
        r.clone()
    })?;
    let counts: Vec<String> = done
        .runs
        .iter()
        .filter(|r| r.words == words)
        .filter_map(|r| Some(format!("{} {}", r.engine, r.count?)))
        .collect();
    if !counts.is_empty() {
        let words = words.replace('`', "'");
        let line = format!("{} `{words}` · {}", store::today(), counts.join(", "));
        store.edit(slug, |t| note::add_search(t, &line))?;
    }
    say(&done);
    Ok(())
}

/// The texts of the best pages, all at the same time.
fn read(store: &Store, slug: &str, most: usize, say: &(dyn Fn(&Results) + Sync)) -> Result<()> {
    let all = store.update(slug, |r| {
        let all = r.to_read(most);
        if !all.is_empty() {
            r.stage = Stage::Reading;
        }
        all
    })?;
    std::thread::scope(|scope| {
        for f in &all {
            scope.spawn(move || {
                let page = net::page(&f.url, PAGE);
                let now = store.update(slug, |r| {
                    keep(store, slug, r, &f.url, page);
                    r.clone()
                });
                if let Ok(now) = now {
                    say(&now);
                }
            });
        }
    });
    Ok(())
}

fn keep(store: &Store, slug: &str, r: &mut Results, url: &str, page: Result<net::Page, String>) {
    let Some(f) = r.find_mut(url) else { return };
    let saved = page.and_then(|p| {
        if f.title.is_empty() {
            f.title = note::line(&p.title);
        }
        store
            .save_page(slug, f.id, &f.title, &f.url, &p.text)
            .map_err(|e| e.to_string())?;
        Ok(p.text.chars().count())
    });
    match saved {
        Ok(n) => (f.chars, f.problem) = (Some(n), None),
        Err(p) => (f.chars, f.problem) = (None, Some(p)),
    }
}

/// Reads one page, which is one more result if no engine found it. Its number.
pub fn fetch(store: &Store, slug: &str, url: &str) -> Result<u32> {
    let page = net::page(url, PAGE).map_err(|e| anyhow::anyhow!("{url}: {e}"))?;
    store.update(slug, |r| {
        if r.find(url).is_none() {
            let hit = Hit {
                title: page.title.clone(),
                url: url.to_owned(),
                text: String::new(),
            };
            r.merge("page", &[hit]);
        }
        keep(store, slug, r, url, Ok(page));
        r.find(url).map_or(0, |f| f.id)
    })
}
