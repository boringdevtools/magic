//! `magic teach` S2: marketplaces, install, update, remove, search, index against a local bare repo.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

use crate::common::{code, err, out};

fn fixture(rel: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/teach")
            .join(rel),
    )
    .unwrap()
}

struct M {
    tmp: TempDir,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", err(&o));
    out(&o)
}

impl M {
    fn new() -> M {
        let m = M {
            tmp: tempfile::tempdir().unwrap(),
        };
        for d in ["home", "cwd", "config", "data", "state", "cache", "work"] {
            fs::create_dir_all(m.p(d)).unwrap();
        }
        git(&m.p("work"), &["init", "-q", "-b", "main"]);
        let bare = m.p("bare.git");
        fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        git(
            &m.p("work"),
            &["remote", "add", "origin", bare.to_str().unwrap()],
        );
        m.write_work("auth0.toml", &fixture("docs/auth0.toml"));
        m.write_work("httpbin.toml", &fixture("docs/httpbin.toml"));
        m
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.tmp.path().join(rel)
    }

    fn url(&self) -> String {
        self.p("bare.git").to_str().unwrap().to_string()
    }

    fn write_work(&self, name: &str, text: &str) {
        fs::write(self.p("work").join(name), text).unwrap();
    }

    /// `teach index`, commit, push; returns the commit sha.
    fn publish(&self) -> String {
        let w = self.p("work");
        let o = self.run(&["index", w.to_str().unwrap()]);
        assert_eq!(code(&o), 0, "{}", err(&o));
        self.commit_push()
    }

    fn commit_push(&self) -> String {
        let w = self.p("work");
        git(&w, &["add", "-A"]);
        git(&w, &["commit", "-q", "-m", "x"]);
        git(&w, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
        git(&w, &["rev-parse", "HEAD"]).trim().to_string()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_env(args, &[])
    }

    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.arg("teach")
            .args(args)
            .current_dir(self.p("cwd"))
            .env_clear()
            .env("HOME", self.p("home"))
            .env("XDG_CONFIG_HOME", self.p("config"))
            .env("XDG_DATA_HOME", self.p("data"))
            .env("XDG_STATE_HOME", self.p("state"))
            .env("XDG_CACHE_HOME", self.p("cache"))
            .env("MAGIC_TEACH_ALLOW_FILE", "1")
            .env("MAGIC_TEACH_DEFAULT_URL", self.p("no-default.git"));
        for (k, v) in env {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    fn add_market(&self) {
        let url = self.url();
        let o = self.run(&["marketplace", "add", &url, "--name", "acme", "--yes"]);
        assert_eq!(code(&o), 0, "{}", err(&o));
    }

    fn installed(&self, market: &str, tool: &str) -> PathBuf {
        self.p(&format!("data/magic/teach/docs/{market}/{tool}.toml"))
    }
}

#[test]
fn index_install_show_header() {
    let m = M::new();
    let sha = m.publish();
    let idx = fs::read_to_string(m.p("work/teach-index.toml")).unwrap();
    assert!(idx.contains("auth0") && idx.contains("httpbin"), "{idx}");
    m.add_market();
    let o = m.run(&["install", "auth0@acme", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "");
    let e = err(&o);
    assert!(e.contains(&sha) && e.contains("sha256"), "{e}");
    let lock = fs::read_to_string(m.p("data/magic/teach/lock.toml")).unwrap();
    assert!(lock.contains("auth0@acme") && lock.contains(&sha), "{lock}");
    let file = fs::read(m.installed("acme", "auth0")).unwrap();
    let hash = {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(&file))
    };
    let o = m.run(&["auth0"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let want = format!("source: acme@{} sha256:{}", &sha[..7], &hash[..8]);
    assert!(out(&o).contains(&want), "{}", out(&o));
}

#[test]
fn market_add_needs_yes_without_tty() {
    let m = M::new();
    m.publish();
    let url = m.url();
    let o = m.run(&["marketplace", "add", &url, "--name", "acme"]);
    assert_eq!(code(&o), 1);
    assert!(!m.p("config/magic/teach.toml").exists());
    let o = m.run(&["marketplace", "list"]);
    assert_eq!(code(&o), 0);
    assert!(!out(&o).contains("acme"));
    m.add_market();
    let o = m.run(&["marketplace", "list"]);
    let lines: Vec<String> = out(&o).lines().map(String::from).collect();
    assert_eq!(lines[0], format!("acme\t{}\tHEAD", m.url()));
    assert!(lines[1].starts_with("default\t"), "{lines:?}");
}

#[test]
fn install_needs_yes_without_tty() {
    let m = M::new();
    m.publish();
    m.add_market();
    let o = m.run(&["install", "auth0@acme"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(!m.installed("acme", "auth0").exists());
    assert!(!m.p("data/magic/teach/lock.toml").exists());
}

#[test]
fn tampered_installed_file_exit_4() {
    let m = M::new();
    m.publish();
    m.add_market();
    assert_eq!(code(&m.run(&["install", "auth0", "--yes"])), 0);
    let f = m.installed("acme", "auth0");
    let mut t = fs::read_to_string(&f).unwrap();
    t.push_str("# edited\n");
    fs::write(&f, t).unwrap();
    let o = m.run(&["auth0"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert_eq!(out(&o), "");
}

#[test]
fn index_hash_mismatch_exit_4() {
    let m = M::new();
    m.publish();
    m.add_market();
    let mut t = fs::read_to_string(m.p("work/auth0.toml")).unwrap();
    t.push_str("\n# changed after indexing\n");
    m.write_work("auth0.toml", &t);
    m.commit_push();
    let o = m.run(&["install", "auth0@acme", "--yes"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(!m.installed("acme", "auth0").exists());
}

#[test]
fn update_diff_pin_and_remove() {
    let m = M::new();
    let first = m.publish();
    m.add_market();
    assert_eq!(code(&m.run(&["install", "auth0@acme", "--yes"])), 0);
    let spec = format!("httpbin@acme#{first}");
    let o = m.run(&["install", &spec, "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        fs::read_to_string(m.p("data/magic/teach/lock.toml"))
            .unwrap()
            .contains("pinned = true")
    );

    let a = fixture("docs/auth0.toml");
    let a2 = a.replacen("summary = \"", "summary = \"Updated: ", 1);
    assert_ne!(a, a2);
    m.write_work("auth0.toml", &a2);
    let h = fixture("docs/httpbin.toml").replacen("summary = \"", "summary = \"New: ", 1);
    m.write_work("httpbin.toml", &h);
    m.publish();

    // without --yes: nothing changes
    let o = m.run(&["update"]);
    assert_eq!(code(&o), 1);
    assert_eq!(fs::read_to_string(m.installed("acme", "auth0")).unwrap(), a);

    let o = m.run(&["update", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let e = err(&o);
    assert!(e.contains("+summary = \"Updated: "), "{e}");
    assert!(e.contains("httpbin@acme") && e.contains("pinned"), "{e}");
    assert_eq!(
        fs::read_to_string(m.installed("acme", "auth0")).unwrap(),
        a2
    );
    assert_eq!(
        fs::read_to_string(m.installed("acme", "httpbin")).unwrap(),
        fixture("docs/httpbin.toml")
    );
    assert_eq!(code(&m.run(&["auth0"])), 0);

    let o = m.run(&["list"]);
    assert!(out(&o).contains("auth0\tacme\tUpdated: "), "{}", out(&o));

    let o = m.run(&["remove", "auth0"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!m.installed("acme", "auth0").exists());
    assert_eq!(code(&m.run(&["auth0"])), 3);
    assert_eq!(code(&m.run(&["remove", "auth0"])), 3);
    assert_eq!(code(&m.run(&["remove", "httpbin@acme"])), 0);
}

#[test]
fn search_uses_cache() {
    let m = M::new();
    m.publish();
    m.add_market();
    let o = m.run(&["search", "AUTH"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let first = out(&o);
    assert!(
        first.lines().any(|l| l.starts_with("auth0@acme\tcli\t")),
        "{first}"
    );
    assert!(!first.contains("httpbin"), "{first}");
    fs::remove_dir_all(m.p("bare.git")).unwrap();
    let o = m.run(&["search", "auth"]);
    assert_eq!(code(&o), 0);
    assert_eq!(out(&o), first);
}

#[test]
fn local_wins_with_one_note() {
    let m = M::new();
    m.publish();
    m.add_market();
    assert_eq!(code(&m.run(&["install", "auth0@acme", "--yes"])), 0);
    let d = m.p("config/magic/teach/docs");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("auth0.toml"), fixture("docs/auth0.toml")).unwrap();
    let o = m.run(&["auth0"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("source: local"), "{}", out(&o));
    assert_eq!(err(&o).lines().count(), 1, "{}", err(&o));
    assert!(err(&o).contains("acme"));
    let o = m.run(&["auth0@acme"]);
    assert!(out(&o).contains("source: acme@"), "{}", out(&o));
    assert_eq!(err(&o), "");
}

#[test]
fn symlinked_doc_refused() {
    let m = M::new();
    m.publish();
    symlink("auth0.toml", m.p("work/link.toml")).unwrap();
    let mut idx = fs::read_to_string(m.p("work/teach-index.toml")).unwrap();
    idx.push_str(&format!(
        "\n[[doc]]\nname = \"link\"\npath = \"link.toml\"\nkind = \"cli\"\nsummary = \"x\"\ndoc_version = 1\nsha256 = \"{}\"\n",
        "0".repeat(64)
    ));
    fs::write(m.p("work/teach-index.toml"), idx).unwrap();
    m.commit_push();
    m.add_market();
    let o = m.run(&["install", "link@acme", "--yes"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("symlink"), "{}", err(&o));
    assert!(!m.installed("acme", "link").exists());
}

#[test]
fn default_market_from_env() {
    let m = M::new();
    m.publish();
    let url = m.url();
    let env = [("MAGIC_TEACH_DEFAULT_URL", url.as_str())];
    let o = m.run_env(&["install", "auth0", "--yes"], &env);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(m.installed("default", "auth0").exists());
    let o = m.run_env(&["marketplace", "list"], &env);
    assert!(
        out(&o).starts_with(&format!("default\t{url}\t")),
        "{}",
        out(&o)
    );
    let o = m.run(&["auth0"]);
    assert!(out(&o).contains("source: default@"), "{}", out(&o));
}

#[test]
fn index_lints_first_and_keeps_owner() {
    let m = M::new();
    m.write_work("bad.toml", "schema = 1\nname = \"bad\"\n");
    let w = m.p("work");
    let o = m.run(&["index", w.to_str().unwrap()]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("bad.toml: error"), "{}", err(&o));
    assert!(!w.join("teach-index.toml").exists());
    fs::remove_file(w.join("bad.toml")).unwrap();
    let o = m.run(&["index", w.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o).trim(), w.join("teach-index.toml").to_str().unwrap());
    let t = fs::read_to_string(w.join("teach-index.toml"))
        .unwrap()
        .replace("owner = \"unknown\"", "owner = \"Acme\"")
        .replacen("name = \"", "name = \"kept-", 1);
    fs::write(w.join("teach-index.toml"), t).unwrap();
    assert_eq!(code(&m.run(&["index", w.to_str().unwrap()])), 0);
    let t = fs::read_to_string(w.join("teach-index.toml")).unwrap();
    assert!(t.contains("owner = \"Acme\"") && t.contains("kept-"), "{t}");
}

#[test]
fn marketplace_remove() {
    let m = M::new();
    m.publish();
    m.add_market();
    assert_eq!(code(&m.run(&["marketplace", "remove", "acme"])), 0);
    assert!(!out(&m.run(&["marketplace", "list"])).contains("acme"));
    assert_eq!(code(&m.run(&["marketplace", "remove", "acme"])), 1);
}

#[test]
fn update_applies_each_tool_with_its_lock() {
    let m = M::new();
    m.publish();
    m.add_market();
    assert_eq!(code(&m.run(&["install", "auth0@acme", "--yes"])), 0);
    assert_eq!(code(&m.run(&["install", "httpbin@acme", "--yes"])), 0);
    for n in ["auth0", "httpbin"] {
        let t = fixture(&format!("docs/{n}.toml")).replacen("summary = \"", "summary = \"New: ", 1);
        m.write_work(&format!("{n}.toml"), &t);
    }
    m.publish();
    let mut t = fs::read_to_string(m.p("work/httpbin.toml")).unwrap();
    t.push_str("\n# after indexing\n");
    m.write_work("httpbin.toml", &t);
    m.commit_push();
    let o = m.run(&["update", "--yes"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(
        fs::read_to_string(m.installed("acme", "auth0"))
            .unwrap()
            .contains("New: ")
    );
    let o = m.run(&["auth0"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
}

#[test]
fn update_repairs_tampered_installed_file() {
    let m = M::new();
    m.publish();
    m.add_market();
    assert_eq!(code(&m.run(&["install", "auth0@acme", "--yes"])), 0);
    let f = m.installed("acme", "auth0");
    fs::write(&f, "garbage\n").unwrap();
    let o = m.run(&["update", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(fs::read_to_string(&f).unwrap(), fixture("docs/auth0.toml"));
    assert_eq!(code(&m.run(&["auth0"])), 0);
    fs::remove_file(&f).unwrap();
    let o = m.run(&["update", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(fs::read_to_string(&f).unwrap(), fixture("docs/auth0.toml"));
}

#[test]
fn bare_install_fails_when_an_earlier_market_is_down() {
    let m = M::new();
    m.publish();
    m.add_market();
    let copy = m.p("bare2.git");
    git(
        m.tmp.path(),
        &["clone", "-q", "--bare", &m.url(), copy.to_str().unwrap()],
    );
    fs::remove_dir_all(m.p("bare.git")).unwrap();
    let url2 = copy.to_str().unwrap().to_string();
    let env = [("MAGIC_TEACH_DEFAULT_URL", url2.as_str())];
    let o = m.run_env(&["install", "auth0", "--yes"], &env);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("auth0@<market>"), "{}", err(&o));
    assert!(err(&o).contains("acme"), "{}", err(&o));
    assert!(!m.installed("default", "auth0").exists());
    let o = m.run_env(&["install", "auth0@default", "--yes"], &env);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("auth0@default"), "{}", err(&o));
}

#[test]
fn index_entry_must_match_the_doc_header() {
    let m = M::new();
    m.publish();
    let p = m.p("work/teach-index.toml");
    let idx = fs::read_to_string(&p).unwrap();
    let idx2 = idx.replacen("summary = \"", "summary = \"Lies: ", 1);
    assert_ne!(idx, idx2);
    fs::write(&p, idx2).unwrap();
    m.commit_push();
    m.add_market();
    let o = m.run(&["install", "auth0@acme", "--yes"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(!m.installed("acme", "auth0").exists());
}

#[test]
fn pinned_install_reads_index_at_pin_and_restores_cache() {
    let m = M::new();
    let first = m.publish();
    fs::remove_file(m.p("work/httpbin.toml")).unwrap();
    m.publish();
    m.add_market();
    let spec = format!("httpbin@acme#{first}");
    let o = m.run(&["install", &spec, "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let spec = format!("httpbin#{first}");
    assert_eq!(code(&m.run(&["install", &spec, "--yes"])), 0);
    let o = m.run(&["search", "httpbin"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "", "stale cache index");
}

#[test]
fn market_add_declined_removes_cache_clone() {
    let m = M::new();
    m.publish();
    let url = m.url();
    let o = m.run(&["marketplace", "add", &url, "--name", "acme"]);
    assert_eq!(code(&o), 1);
    assert!(!m.p("cache/magic/teach/src/acme").exists());
    assert!(!m.p("cache/teach/src/acme").exists());
}

// ---- marketplace overlays ----

/// A second repo (`work2` / `bare2.git`) holding only `overlays/auth0.toml`.
fn overlay_repo(m: &M, overlay: &str) {
    let w = m.p("work2");
    let bare = m.p("bare2.git");
    fs::create_dir_all(w.join("overlays")).unwrap();
    fs::create_dir_all(&bare).unwrap();
    git(&w, &["init", "-q", "-b", "main"]);
    git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    git(&w, &["remote", "add", "origin", bare.to_str().unwrap()]);
    fs::write(w.join("overlays/auth0.toml"), overlay).unwrap();
}

fn publish2(m: &M) -> String {
    let w = m.p("work2");
    let o = m.run(&["index", w.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    git(&w, &["add", "-A"]);
    git(&w, &["commit", "-q", "-m", "x"]);
    git(&w, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    git(&w, &["rev-parse", "HEAD"]).trim().to_string()
}

fn add_named(m: &M, url: &str, name: &str) {
    let o = m.run(&["marketplace", "add", url, "--name", name, "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
}

fn overlay_file(m: &M, market: &str) -> PathBuf {
    m.p(&format!("data/magic/teach/overlays/{market}/auth0.toml"))
}

fn lock_text(m: &M) -> String {
    fs::read_to_string(m.p("data/magic/teach/lock.toml")).unwrap()
}

#[test]
fn index_writes_overlay_entries() {
    let m = M::new();
    overlay_repo(&m, &fixture("overlays/auth0.toml"));
    publish2(&m);
    let idx = fs::read_to_string(m.p("work2/teach-index.toml")).unwrap();
    assert!(
        idx.contains("[[overlay]]") && idx.contains("overlays/auth0.toml"),
        "{idx}"
    );
    assert!(!idx.contains("[[doc]]"), "{idx}");
    // a repo without overlays writes no overlay key
    m.publish();
    let idx = fs::read_to_string(m.p("work/teach-index.toml")).unwrap();
    assert!(!idx.contains("overlay"), "{idx}");
}

#[test]
fn index_rejects_overlay_against_same_repo_doc() {
    let m = M::new();
    fs::create_dir_all(m.p("work/overlays")).unwrap();
    fs::write(
        m.p("work/overlays/auth0.toml"),
        fixture("overlays/undeclared.toml"),
    )
    .unwrap();
    let w = m.p("work");
    let o = m.run(&["index", w.to_str().unwrap()]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("overlays/auth0.toml"), "{}", err(&o));
}

#[test]
fn install_overlay_from_other_market() {
    let m = M::new();
    m.publish();
    overlay_repo(&m, &fixture("overlays/auth0.toml"));
    let sha2 = publish2(&m);
    add_named(&m, &m.url(), "def");
    add_named(&m, m.p("bare2.git").to_str().unwrap(), "acme");

    // overlay without a doc: exit 3
    let o = m.run(&["install", "auth0@acme", "--yes"]);
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(err(&o).contains("install the doc first"), "{}", err(&o));
    assert!(!overlay_file(&m, "acme").exists());

    let o = m.run(&["install", "auth0@def", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!overlay_file(&m, "def").exists());
    // a market with only an overlay does not satisfy a bare install of another tool
    let o = m.run(&["install", "auth0@acme", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        fs::read_to_string(overlay_file(&m, "acme")).unwrap(),
        fixture("overlays/auth0.toml")
    );
    assert!(!m.installed("acme", "auth0").exists());
    let lock = lock_text(&m);
    assert!(
        lock.contains("[overlay.\"auth0@acme\"]") && lock.contains(&sha2),
        "{lock}"
    );
    let o = m.run(&["install", "auth0@acme", "--yes"]);
    assert!(err(&o).contains("already installed"), "{}", err(&o));

    // update picks up a new overlay commit
    fs::write(
        m.p("work2/overlays/auth0.toml"),
        fixture("overlays/auth0_v2.toml"),
    )
    .unwrap();
    let sha3 = publish2(&m);
    let o = m.run(&["update", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("updated auth0@acme"), "{}", err(&o));
    assert_eq!(
        fs::read_to_string(overlay_file(&m, "acme")).unwrap(),
        fixture("overlays/auth0_v2.toml")
    );
    assert!(lock_text(&m).contains(&sha3));

    // remove deletes the overlay (market only has an overlay: counted as installed)
    let o = m.run(&["remove", "auth0@acme"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!overlay_file(&m, "acme").exists());
    assert!(!lock_text(&m).contains("overlay"));
    assert!(m.installed("def", "auth0").exists());
}

#[test]
fn bare_install_takes_the_docs_market_overlay() {
    let m = M::new();
    fs::create_dir_all(m.p("work/overlays")).unwrap();
    fs::write(
        m.p("work/overlays/auth0.toml"),
        fixture("overlays/auth0.toml"),
    )
    .unwrap();
    m.publish();
    add_named(&m, &m.url(), "def");
    let o = m.run(&["install", "auth0", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(m.installed("def", "auth0").exists());
    assert!(overlay_file(&m, "def").exists());
    let o = m.run(&["remove", "auth0"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!m.installed("def", "auth0").exists() && !overlay_file(&m, "def").exists());
}

#[test]
fn overlay_with_undeclared_var_is_rejected() {
    let m = M::new();
    m.publish();
    // bypass `index` (it would refuse): hand-write the entry
    overlay_repo(&m, &fixture("overlays/undeclared.toml"));
    let w = m.p("work2");
    let text = fixture("overlays/undeclared.toml");
    let idx = format!(
        "schema = 1\nname = \"o\"\nowner = \"o\"\n[[overlay]]\nname = \"auth0\"\npath = \"overlays/auth0.toml\"\nsha256 = \"{}\"\n",
        sha256(text.as_bytes())
    );
    fs::write(w.join("teach-index.toml"), idx).unwrap();
    git(&w, &["add", "-A"]);
    git(&w, &["commit", "-q", "-m", "x"]);
    git(&w, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    add_named(&m, &m.url(), "def");
    add_named(&m, m.p("bare2.git").to_str().unwrap(), "acme");
    assert_eq!(code(&m.run(&["install", "auth0@def", "--yes"])), 0);
    let o = m.run(&["install", "auth0@acme", "--yes"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(!overlay_file(&m, "acme").exists());
}

fn sha256(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(b))
}

#[test]
fn tampered_repo_overlay_exit_4() {
    let m = M::new();
    m.publish();
    overlay_repo(&m, &fixture("overlays/auth0.toml"));
    publish2(&m);
    fs::write(
        m.p("work2/overlays/auth0.toml"),
        fixture("overlays/auth0_v2.toml"),
    )
    .unwrap();
    let w = m.p("work2");
    git(&w, &["add", "-A"]);
    git(&w, &["commit", "-q", "-m", "tamper"]);
    git(&w, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    add_named(&m, &m.url(), "def");
    add_named(&m, m.p("bare2.git").to_str().unwrap(), "acme");
    assert_eq!(code(&m.run(&["install", "auth0@def", "--yes"])), 0);
    let o = m.run(&["install", "auth0@acme", "--yes"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(!overlay_file(&m, "acme").exists());
}

const ACME_OVERLAY: &str =
    "[vars]\ntenant = \"acme.eu.auth0.com\"\n[[gotcha]]\ntext = \"Acme tenants are read-only.\"\n";

#[test]
fn show_merges_market_overlay_with_user_on_top() {
    let m = M::new();
    m.publish();
    overlay_repo(&m, ACME_OVERLAY);
    publish2(&m);
    add_named(&m, &m.url(), "def");
    add_named(&m, m.p("bare2.git").to_str().unwrap(), "acme");
    assert_eq!(code(&m.run(&["install", "auth0@def", "--yes"])), 0);
    assert_eq!(code(&m.run(&["install", "auth0@acme", "--yes"])), 0);

    let user = m.p("config/magic/teach/overlays/auth0.toml");
    fs::create_dir_all(user.parent().unwrap()).unwrap();
    fs::write(&user, "[vars]\ntenant = \"mine.auth0.com\"\n").unwrap();
    let o = m.run(&["auth0"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let page = out(&o);
    assert!(page.contains("overlay: acme, user"), "{page}");
    assert!(
        page.contains("Lines tagged (user), (project) or (acme) are local additions."),
        "{page}"
    );
    assert!(page.contains("- tenant = mine.auth0.com (user)"), "{page}");
    assert!(
        page.contains("- (acme) Acme tenants are read-only."),
        "{page}"
    );

    fs::remove_file(&user).unwrap();
    let page = out(&m.run(&["auth0"]));
    assert!(
        page.contains("- tenant = acme.eu.auth0.com (acme)"),
        "{page}"
    );
    assert!(page.contains("overlay: acme\n"), "{page}");

    // a violation against the shown doc: exit 1, names the file, suggests remove
    let f = overlay_file(&m, "acme");
    let bad = "[vars]\nnope = \"x\"\n";
    fs::write(&f, bad).unwrap();
    let lock = m.p("data/magic/teach/lock.toml");
    let t = fs::read_to_string(&lock).unwrap();
    let old = lock_sha(&t, "auth0@acme");
    fs::write(&lock, t.replace(&old, &sha256(bad.as_bytes()))).unwrap();
    let o = m.run(&["auth0"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(
        err(&o).contains("auth0.toml: error:") && err(&o).contains("teach remove auth0@acme"),
        "{}",
        err(&o)
    );

    // tampered installed overlay: exit 4
    fs::write(&f, ACME_OVERLAY).unwrap();
    let o = m.run(&["auth0"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
}

/// The sha256 recorded for the overlay lock entry `key`.
fn lock_sha(lock: &str, key: &str) -> String {
    let at = lock.find(&format!("[overlay.\"{key}\"]")).unwrap();
    let rest = &lock[at..];
    let i = rest.find("sha256 = \"").unwrap() + 10;
    rest[i..i + 64].to_string()
}

// ---- overlay install/update edge cases ----

/// Market `def` = doc only, market `acme` = overlay only (`ACME_OVERLAY`); both installed.
fn two_markets(m: &M) -> String {
    m.publish();
    overlay_repo(m, ACME_OVERLAY);
    let sha2 = publish2(m);
    add_named(m, &m.url(), "def");
    add_named(m, m.p("bare2.git").to_str().unwrap(), "acme");
    assert_eq!(code(&m.run(&["install", "auth0@def", "--yes"])), 0);
    assert_eq!(code(&m.run(&["install", "auth0@acme", "--yes"])), 0);
    sha2
}

/// One market `def` holding the doc and `overlays/auth0.toml`.
fn one_market_with_overlay(m: &M) -> String {
    fs::create_dir_all(m.p("work/overlays")).unwrap();
    fs::write(m.p("work/overlays/auth0.toml"), ACME_OVERLAY).unwrap();
    let sha = m.publish();
    add_named(m, &m.url(), "def");
    sha
}

fn set_overlay2(m: &M, text: &str) -> String {
    fs::write(m.p("work2/overlays/auth0.toml"), text).unwrap();
    publish2(m)
}

const ACME_OVERLAY2: &str = "[vars]\ntenant = \"other.eu.auth0.com\"\n";

#[test]
fn update_skips_pinned_overlay() {
    let m = M::new();
    m.publish();
    overlay_repo(&m, ACME_OVERLAY);
    let sha2 = publish2(&m);
    add_named(&m, &m.url(), "def");
    add_named(&m, m.p("bare2.git").to_str().unwrap(), "acme");
    assert_eq!(code(&m.run(&["install", "auth0@def", "--yes"])), 0);
    let spec = format!("auth0@acme#{sha2}");
    let o = m.run(&["install", &spec, "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(lock_text(&m).contains("pinned = true"));
    set_overlay2(&m, ACME_OVERLAY2);
    let o = m.run(&["update", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        err(&o).contains("overlay auth0@acme is pinned"),
        "{}",
        err(&o)
    );
    assert_eq!(
        fs::read_to_string(overlay_file(&m, "acme")).unwrap(),
        ACME_OVERLAY
    );
}

#[test]
fn sha_pin_applies_to_doc_and_overlay() {
    let m = M::new();
    let sha = one_market_with_overlay(&m);
    let spec = format!("auth0@def#{sha}");
    let o = m.run(&["install", &spec, "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(m.installed("def", "auth0").exists() && overlay_file(&m, "def").exists());
    let lock = lock_text(&m);
    assert_eq!(lock.matches("pinned = true").count(), 2, "{lock}");
}

#[test]
fn doc_update_revalidates_market_overlay() {
    let m = M::new();
    one_market_with_overlay(&m);
    assert_eq!(code(&m.run(&["install", "auth0@def", "--yes"])), 0);
    let old = fs::read_to_string(m.installed("def", "auth0")).unwrap();
    // new doc without var `tenant`; hand-add the overlay entry (`index` would refuse it)
    let new = old
        .replace("name = \"tenant\"", "name = \"domain\"")
        .replace("{{tenant}}", "{{domain}}");
    assert_ne!(old, new);
    m.write_work("auth0.toml", &new);
    let ov = fs::read(m.p("work/overlays/auth0.toml")).unwrap();
    fs::remove_file(m.p("work/overlays/auth0.toml")).unwrap();
    let w = m.p("work");
    assert_eq!(code(&m.run(&["index", w.to_str().unwrap()])), 0);
    fs::write(m.p("work/overlays/auth0.toml"), &ov).unwrap();
    let mut idx = fs::read_to_string(m.p("work/teach-index.toml")).unwrap();
    idx.push_str(&format!(
        "\n[[overlay]]\nname = \"auth0\"\npath = \"overlays/auth0.toml\"\nsha256 = \"{}\"\n",
        sha256(&ov)
    ));
    fs::write(m.p("work/teach-index.toml"), idx).unwrap();
    m.commit_push();
    let o = m.run(&["update", "--yes"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("overlays/auth0.toml"), "{}", err(&o));
    assert_eq!(
        fs::read_to_string(m.installed("def", "auth0")).unwrap(),
        old
    );
}

#[test]
fn update_refreshes_lock_only_without_asking() {
    let m = M::new();
    m.publish();
    overlay_repo(&m, ACME_OVERLAY);
    publish2(&m);
    add_named(&m, &m.url(), "def");
    add_named(&m, m.p("bare2.git").to_str().unwrap(), "acme");
    assert_eq!(code(&m.run(&["install", "auth0@def", "--yes"])), 0);
    assert_eq!(code(&m.run(&["install", "auth0@acme", "--yes"])), 0);
    fs::write(m.p("work2/README"), "x\n").unwrap();
    let sha3 = publish2(&m);
    // no --yes and no tty: must not need to ask
    let o = m.run(&["update", "auth0"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(lock_text(&m).contains(&sha3));
    assert_eq!(
        fs::read_to_string(overlay_file(&m, "acme")).unwrap(),
        ACME_OVERLAY
    );
}

#[test]
fn update_propagates_tampered_doc_when_doc_is_pinned() {
    let m = M::new();
    let sha = one_market_with_overlay(&m);
    let spec = format!("auth0@def#{sha}");
    assert_eq!(code(&m.run(&["install", &spec, "--yes"])), 0);
    // doc pinned, overlay not
    let lock = lock_text(&m);
    let at = lock.find("[overlay.").unwrap();
    let (a, b) = lock.split_at(at);
    fs::write(
        m.p("data/magic/teach/lock.toml"),
        format!("{a}{}", b.replace("pinned = true", "pinned = false")),
    )
    .unwrap();
    let f = m.installed("def", "auth0");
    let mut t = fs::read_to_string(&f).unwrap();
    t.push_str("# edited\n");
    fs::write(&f, t).unwrap();
    let o = m.run(&["update", "--yes"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
}

#[test]
fn declined_overlay_install_writes_nothing() {
    let m = M::new();
    one_market_with_overlay(&m);
    let o = m.run(&["install", "auth0@def"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(!m.installed("def", "auth0").exists());
    assert!(!overlay_file(&m, "def").exists());
    assert!(!m.p("data/magic/teach/lock.toml").exists());
}

#[test]
fn missing_or_changed_installed_overlay_exit_4() {
    let m = M::new();
    two_markets(&m);
    let f = overlay_file(&m, "acme");
    fs::write(&f, ACME_OVERLAY2).unwrap();
    assert_eq!(code(&m.run(&["auth0"])), 4);
    fs::remove_file(&f).unwrap();
    assert_eq!(code(&m.run(&["auth0"])), 4);
}

#[test]
fn remove_is_ambiguous_with_an_overlay_only_market() {
    let m = M::new();
    two_markets(&m);
    let o = m.run(&["remove", "auth0"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("def, acme"), "{}", err(&o));
    assert!(overlay_file(&m, "acme").exists());
    let o = m.run(&["remove", "auth0@acme"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!overlay_file(&m, "acme").exists());
    assert!(!lock_text(&m).contains("auth0@acme"));
    assert!(m.installed("def", "auth0").exists());
}

#[test]
fn install_notes_an_overlay_gone_from_the_index() {
    let m = M::new();
    one_market_with_overlay(&m);
    assert_eq!(code(&m.run(&["install", "auth0@def", "--yes"])), 0);
    fs::remove_file(m.p("work/overlays/auth0.toml")).unwrap();
    m.publish();
    let o = m.run(&["install", "auth0@def", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        err(&o).contains("overlay auth0@def is no longer in the marketplace"),
        "{}",
        err(&o)
    );
    assert!(overlay_file(&m, "def").exists());
}

#[test]
fn index_escapes_overlay_names_and_refuses_symlinked_dir() {
    let m = M::new();
    fs::create_dir_all(m.p("work/overlays")).unwrap();
    fs::write(m.p("work/overlays/a\u{1b}[31mb.toml"), "[vars]\n").unwrap();
    let w = m.p("work");
    let o = m.run(&["index", w.to_str().unwrap()]);
    assert_eq!(code(&o), 1);
    assert!(!err(&o).contains('\u{1b}'), "{:?}", err(&o));
    assert!(err(&o).contains("not a valid tool name"), "{}", err(&o));

    let m = M::new();
    fs::create_dir_all(m.p("elsewhere")).unwrap();
    fs::write(m.p("elsewhere/auth0.toml"), ACME_OVERLAY).unwrap();
    symlink(m.p("elsewhere"), m.p("work/overlays")).unwrap();
    let w = m.p("work");
    let o = m.run(&["index", w.to_str().unwrap()]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("symlink"), "{}", err(&o));
}

#[test]
fn index_caps_overlay_count() {
    let m = M::new();
    fs::create_dir_all(m.p("work/overlays")).unwrap();
    for i in 0..1001 {
        fs::write(m.p(&format!("work/overlays/o{i}.toml")), "[vars]\n").unwrap();
    }
    let w = m.p("work");
    let o = m.run(&["index", w.to_str().unwrap()]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("more than 1000 overlays"), "{}", err(&o));
}
