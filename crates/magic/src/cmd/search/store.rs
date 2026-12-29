//! Where searches are: one Markdown file each in a git clone, `<year>/<name>.md`, and what can be
//! had again (results, page texts) in the cache of this computer.

use super::note::{self, Note, Texts};
use super::results::{Results, page_file};
use super::run;
use crate::cmd::config::repo::Repo;
use crate::cmd::teach::store::write_atomic;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub struct Store {
    /// The clone.
    pub dir: PathBuf,
    pub cache: PathBuf,
}

pub struct Entry {
    pub slug: String,
    /// In the clone.
    pub file: String,
    pub text: String,
    pub note: Note,
    changed: SystemTime,
}

#[cfg(test)]
impl Entry {
    pub fn for_test(slug: &str, file: &str) -> Entry {
        Entry {
            slug: slug.into(),
            file: file.into(),
            text: String::new(),
            note: Note::default(),
            changed: SystemTime::UNIX_EPOCH,
        }
    }
}

fn base(var: &str, home: &str) -> PathBuf {
    let set = std::env::var_os(var).map(PathBuf::from);
    set.filter(|p| p.is_absolute())
        .unwrap_or_else(|| palette_core::fx::home().join(home))
        .join("magic/search")
}

/// `2026-12-29`, here and now.
pub fn today() -> String {
    let out = std::process::Command::new("date").arg("+%F").output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

pub fn valid(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 80
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Store {
    pub fn from_env() -> Store {
        Store {
            dir: base("XDG_DATA_HOME", ".local/share"),
            cache: base("XDG_CACHE_HOME", ".cache"),
        }
    }

    /// Newest first.
    pub fn list(&self) -> Vec<Entry> {
        let mut all = Vec::new();
        let years = std::fs::read_dir(&self.dir).into_iter().flatten().flatten();
        for year in years {
            let name = year.file_name().to_string_lossy().into_owned();
            if name.len() != 4 || !name.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            for f in std::fs::read_dir(year.path())
                .into_iter()
                .flatten()
                .flatten()
            {
                let file = f.file_name().to_string_lossy().into_owned();
                let Some(slug) = file.strip_suffix(".md").filter(|s| valid(s)) else {
                    continue;
                };
                let Ok(meta) = f.metadata() else { continue };
                if !meta.is_file() || meta.len() > 1024 * 1024 {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(f.path()) else {
                    continue;
                };
                all.push(Entry {
                    slug: slug.to_owned(),
                    file: format!("{name}/{file}"),
                    note: note::parse(&text),
                    text,
                    changed: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                });
            }
        }
        all.sort_by(|a, b| {
            (&b.note.date, b.changed, &a.slug).cmp(&(&a.note.date, a.changed, &b.slug))
        });
        all
    }

    /// Those with all the words; words in the question count more.
    pub fn matching(&self, words: &str) -> Vec<Entry> {
        let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
        let mut all = self.list();
        all.retain(|e| {
            let text = e.text.to_lowercase();
            words.iter().all(|w| text.contains(w))
        });
        if !words.is_empty() {
            all.sort_by_key(|e| {
                let q = e.note.question.to_lowercase();
                usize::MAX - words.iter().filter(|w| q.contains(*w)).count()
            });
        }
        all
    }

    pub fn find(&self, slug: &str) -> Result<Entry> {
        // Also a path that Claude or a shell completes.
        let slug = slug.rsplit('/').next().unwrap_or(slug);
        let slug = slug.strip_suffix(".md").unwrap_or(slug);
        let found = self.list().into_iter().find(|e| e.slug == slug);
        found.with_context(|| format!("no search {slug:?}\n  see: magic search list"))
    }

    pub fn asked(&self, question: &str) -> Option<Entry> {
        let q = note::plain(question);
        self.list()
            .into_iter()
            .find(|e| note::plain(&e.note.question) == q)
    }

    pub fn create(&self, question: &str, tags: &[String]) -> Result<Entry> {
        self.ensure()?;
        let _lock = self.lock()?;
        let date = today();
        let year = date.get(..4).context("cannot run date")?;
        let first = note::slug(question);
        let taken: Vec<String> = self.list().into_iter().map(|e| e.slug).collect();
        let slug = std::iter::once(first.clone())
            .chain((2..).map(|n| format!("{first}-{n}")))
            .find(|s| !taken.contains(s))
            .unwrap_or(first);
        let path = self.dir.join(year).join(format!("{slug}.md"));
        write_atomic(
            &path,
            note::new(question, &date, tags).as_bytes(),
            Some(0o600),
        )?;
        let cache = self.cache_of(&slug);
        // Left over from a search of that name that is gone.
        if cache.exists() {
            std::fs::remove_dir_all(&cache)?;
        }
        self.save(
            &slug,
            &Results {
                question: note::line(question),
                ..Results::default()
            },
        )?;
        self.find(&slug)
    }

    pub fn path(&self, e: &Entry) -> PathBuf {
        self.dir.join(&e.file)
    }

    pub fn cache_of(&self, slug: &str) -> PathBuf {
        self.cache.join(slug)
    }

    /// Of this computer: Claude, the window and the engines change the same files.
    fn lock(&self) -> Result<std::fs::File> {
        std::fs::create_dir_all(&self.cache)?;
        let f = std::fs::File::create(self.cache.join("lock"))?;
        f.lock()?;
        Ok(f)
    }

    /// Changes the text of a search, if it does change.
    pub fn edit(&self, slug: &str, change: impl FnOnce(&str) -> String) -> Result<()> {
        let _lock = self.lock()?;
        let e = self.find(slug)?;
        let new = change(&e.text);
        if new != e.text {
            write_atomic(&self.path(&e), new.as_bytes(), Some(0o600))?;
        }
        Ok(())
    }

    pub fn results(&self, slug: &str) -> Results {
        let text = std::fs::read_to_string(self.cache_of(slug).join("results.json"));
        text.ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn save(&self, slug: &str, r: &Results) -> Result<()> {
        let dir = self.cache_of(slug);
        write_atomic(&dir.join("list.md"), r.list(&dir).as_bytes(), Some(0o600))?;
        write_atomic(
            &dir.join("results.json"),
            &serde_json::to_vec(r)?,
            Some(0o600),
        )
    }

    pub fn update<T>(&self, slug: &str, change: impl FnOnce(&mut Results) -> T) -> Result<T> {
        let _lock = self.lock()?;
        let mut r = self.results(slug);
        let out = change(&mut r);
        self.save(slug, &r)?;
        Ok(out)
    }

    pub fn save_page(&self, slug: &str, id: u32, title: &str, url: &str, text: &str) -> Result<()> {
        let text = format!("{title}\n{url}\n\n{text}");
        let to = self.cache_of(slug).join(page_file(id));
        write_atomic(&to, text.as_bytes(), Some(0o600))
    }

    /// What is known of a page; `fetch` reads it again if the cache has it no more.
    pub fn texts(&self, slug: &str, url: &str, fetch: bool) -> Texts {
        let r = self.results(slug);
        let found = r.find(url);
        let read = |id| std::fs::read_to_string(self.cache_of(slug).join(page_file(id))).ok();
        let mut page = found.and_then(|f| read(f.id));
        let failed = found.is_some_and(|f| f.problem.is_some());
        if page.is_none() && fetch && !failed {
            page = run::fetch(self, slug, url).ok().and_then(read);
        }
        Texts {
            page,
            engine: found.map(|f| f.text.clone()).unwrap_or_default(),
            found: found.is_some(),
        }
    }

    pub fn check(&self, e: &Entry, fetch: bool) -> note::Report {
        note::check(&e.text, &|url| self.texts(&e.slug, url, fetch))
    }

    /// Results of searches that nobody opened for so long.
    pub fn sweep(&self, days: u32) {
        let old = Duration::from_secs(u64::from(days) * 24 * 3600);
        for d in std::fs::read_dir(&self.cache)
            .into_iter()
            .flatten()
            .flatten()
        {
            let file = d.path().join("results.json");
            let age = file.metadata().and_then(|m| m.modified());
            let age = age.ok().and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a > old) {
                _ = std::fs::remove_dir_all(d.path());
            }
        }
    }

    pub fn remove(&self, e: &Entry) -> Result<()> {
        std::fs::remove_file(self.path(e))?;
        _ = std::fs::remove_dir_all(self.cache_of(&e.slug));
        Ok(())
    }

    // --- git ---

    pub fn repo(&self) -> Repo {
        Repo {
            dir: self.dir.clone(),
        }
    }

    /// A git repository, also before there is one on GitHub.
    pub fn ensure(&self) -> Result<()> {
        if self.dir.join(".git").is_dir() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        let repo = self.repo();
        repo.git(&["init", "--quiet", "--initial-branch=main"])?;
        for (key, value) in [("user.email", "magic@localhost"), ("user.name", "magic")] {
            if repo.try_git(&["config", key])?.code != Some(0) {
                repo.git(&["config", key, value])?;
            }
        }
        Ok(())
    }

    pub fn origin(&self) -> Option<String> {
        self.repo().url().ok()
    }

    /// Commits, takes what other computers wrote, sends. `Ok(Some)` is why it was not sent.
    pub fn sync(&self) -> Result<Option<String>> {
        self.ensure()?;
        std::fs::create_dir_all(&self.cache)?;
        let lock = std::fs::File::create(self.cache.join("sync.lock"))?;
        lock.lock()?;
        let repo = self.repo();
        self.commit(&repo)?;
        if self.origin().is_none() {
            return Ok(None);
        }
        for _ in 0..3 {
            if let Some(problem) = repo.fetch()? {
                return Ok(Some(problem));
            }
            if let Some(theirs) = repo.remote()? {
                self.merge(&repo, &theirs)?;
                if repo.head()?.as_deref() == Some(theirs.as_str()) {
                    self.synced();
                    return Ok(None);
                }
            }
            if repo.head()?.is_none() {
                return Ok(None);
            }
            let to = format!("HEAD:refs/heads/{}", repo.branch()?);
            let out = repo.try_git(&["push", "--quiet", "origin", &to])?;
            if out.code == Some(0) {
                self.synced();
                return Ok(None);
            }
            let why = out.stderr.trim().to_owned();
            if !why.contains("fetch first") && !why.contains("rejected") {
                return Ok(Some(why));
            }
        }
        Ok(Some("another computer sends at the same time".into()))
    }

    fn synced(&self) {
        _ = std::fs::write(self.cache.join("synced"), "");
    }

    /// Whether the last sync was long enough ago to look again.
    pub fn stale(&self) -> bool {
        let last = std::fs::metadata(self.cache.join("synced")).and_then(|m| m.modified());
        let age = last.ok().and_then(|t| t.elapsed().ok());
        age.is_none_or(|a| a > Duration::from_secs(600))
    }

    fn commit(&self, repo: &Repo) -> Result<()> {
        let _lock = self.lock()?;
        repo.commit(|changed| {
            let name = |f: &String| f.rsplit('/').next().unwrap_or(f).replace(".md", "");
            match changed {
                [one] => format!("search: {}", name(one)),
                all => format!("search: {} files", all.len()),
            }
        })?;
        Ok(())
    }

    /// Both sides of a file that both changed are kept: theirs beside ours.
    fn merge(&self, repo: &Repo, theirs: &str) -> Result<()> {
        let _lock = self.lock()?;
        let Some(ours) = repo.head()? else {
            repo.git(&["reset", "--quiet", "--hard", theirs])?;
            return Ok(());
        };
        if repo.has(&ours, theirs)? {
            return Ok(());
        }
        let out = repo.try_git(&[
            "merge",
            "--quiet",
            "--no-edit",
            "--allow-unrelated-histories",
            theirs,
        ])?;
        if out.code == Some(0) {
            return Ok(());
        }
        let both = repo.list(&["diff", "--name-only", "--diff-filter=U", "-z"])?;
        if both.is_empty() {
            _ = repo.try_git(&["merge", "--abort"]);
            bail!("git merge: {}", out.stderr.trim());
        }
        for file in both {
            let at = |commit: &str| -> Result<Option<String>> {
                let out = repo.try_git(&["show", &format!("{commit}:{file}")])?;
                Ok((out.code == Some(0)).then_some(out.stdout))
            };
            let (mine, other) = (at(&ours)?, at(theirs)?);
            // One side removed it: the text wins.
            repo.take(if mine.is_some() { &ours } else { theirs }, &file)?;
            if let (Some(_), Some(text)) = (mine, other)
                && let Some(name) = file.strip_suffix(".md").filter(|n| *n != "README")
            {
                let beside = free(&repo.dir, name);
                write_atomic(&beside, text.as_bytes(), Some(0o600))?;
            }
        }
        repo.git(&["add", "--all", "--force", "."])?;
        repo.git(&["commit", "--quiet", "--no-edit"])?;
        Ok(())
    }
}

fn free(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(format!("{name}-other.md"));
    std::iter::once(first.clone())
        .chain((2..100).map(|n| dir.join(format!("{name}-other-{n}.md"))))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(root: &Path, name: &str) -> Store {
        Store {
            dir: root.join(name).join("data"),
            cache: root.join(name).join("cache"),
        }
    }

    #[test]
    fn searches_are_made_found_and_removed() {
        let t = tempfile::tempdir().unwrap();
        let s = store(t.path(), "a");
        assert!(s.list().is_empty());
        let a = s.create("What is Rust?", &[]).unwrap();
        let b = s.create("what is rust", &["code".into()]).unwrap();
        assert_eq!((a.slug.as_str(), b.slug.as_str()), ("rust", "rust-2"));
        s.edit("rust", |t| {
            t.replace("## Answer\n", "## Answer\n\nA Language\n")
        })
        .unwrap();
        assert_eq!(s.find("2026/rust.md").unwrap().note.answer, "A Language");
        assert_eq!(s.matching("language rust").len(), 1);
        assert_eq!(s.matching("rust").len(), 2);
        assert!(s.asked("What is  Rust?").is_some());
        assert!(s.asked("What is Go?").is_none());
        s.update("rust", |r| r.question = "x".into()).unwrap();
        assert!(s.cache_of("rust").join("list.md").exists());
        s.remove(&a).unwrap();
        assert!(s.find("rust").is_err() && !s.cache_of("rust").exists());
        assert!(!valid("../x") && !valid("") && valid("a-1"));
    }

    #[test]
    fn two_computers_keep_everything() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (store(t.path(), "a"), store(t.path(), "b"));
        let server = t.path().join("server.git");
        let out = std::process::Command::new("git")
            .args(["init", "--quiet", "--bare", "--initial-branch=main"])
            .arg(&server)
            .status();
        assert!(out.unwrap().success());
        a.create("First one", &[]).unwrap();
        b.create("Second thing", &[]).unwrap();
        b.create("First one", &[]).unwrap();
        b.edit("first-one", |t| {
            t.replace("## Unsure", "From b\n\n## Unsure")
        })
        .unwrap();
        for s in [&a, &b] {
            s.ensure().unwrap();
            assert_eq!(s.sync().unwrap(), None);
            let url = server.display().to_string();
            s.repo().git(&["remote", "add", "origin", &url]).unwrap();
        }
        assert_eq!(a.sync().unwrap(), None);
        assert!(!a.stale());
        assert_eq!(b.sync().unwrap(), None);
        assert_eq!(a.sync().unwrap(), None);
        let names = |s: &Store| {
            let mut n: Vec<String> = s.list().into_iter().map(|e| e.slug).collect();
            n.sort();
            n
        };
        assert_eq!(names(&a), ["first-one", "first-one-other", "second-thing"]);
        assert_eq!(names(&a), names(&b));
        assert_eq!(b.find("first-one").unwrap().note.answer, "From b");
        assert_eq!(b.find("first-one-other").unwrap().note.answer, "");
        // Removed there, changed here: the text stays.
        a.remove(&a.find("second-thing").unwrap()).unwrap();
        b.edit("second-thing", |t| note::set_status(t, "done"))
            .unwrap();
        assert_eq!(a.sync().unwrap(), None);
        assert_eq!(b.sync().unwrap(), None);
        assert_eq!(a.sync().unwrap(), None);
        assert_eq!(a.find("second-thing").unwrap().note.status, "done");
        std::fs::remove_dir_all(&server).unwrap();
        assert!(a.sync().unwrap().is_some(), "says that it was not sent");
    }
}
