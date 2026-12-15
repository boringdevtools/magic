//! Marketplaces and plugin install/update for `magic palette` (T3.2). Reuses teach's git, url and
//! atomic-write code in place. Settings (`palette.toml`) are edited as a generic TOML table:
//! only `default`, `[[marketplace]]` and `[plugins] enabled` are touched.
//! Nothing from a plugin runs here. Exit codes: 0 ok, 1 error, 2 usage, 3 not found, 4 integrity.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use palette_core::host::hash::dir_sha256;
use palette_core::host::registry::{self, Installed, Lock, LockEntry, MarketLock, lock_key};
use palette_core::manifest::{self, Manifest};
use palette_core::paths::Paths;
use serde::Deserialize;

use super::consent::{self, Consent};
use super::{Action, plugin_cli};
use crate::cmd::teach::git::{self, DEFAULT_TIMEOUT};
use crate::cmd::teach::index::{Marketplace, check_market_name, check_ref, normalize_url};
use crate::cmd::teach::store::{escape_controls, read_capped, write_atomic};

pub const DEFAULT_REPO: &str = "boringdevtools/magic";
pub const INDEX_FILE: &str = "palette-index.toml";

/// An error with its own exit code; `finish` prints `palette: <msg>` and exits.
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

/// Print a `Coded` error and exit with its code; other errors pass through.
pub fn finish(res: Result<()>) -> Result<()> {
    if let Err(e) = &res
        && let Some(c) = e.downcast_ref::<Coded>()
    {
        if !c.msg.is_empty() {
            eprintln!("palette: {c}");
        }
        std::process::exit(c.code);
    }
    res
}

pub(super) fn allow_file() -> bool {
    std::env::var("MAGIC_TEACH_ALLOW_FILE").is_ok_and(|v| v == "1")
}

fn git_err(e: String) -> anyhow::Error {
    coded(1, escape_controls(&e))
}

pub fn lock_read(paths: &Paths) -> Result<Lock> {
    registry::read_lock(paths).map_err(|e| coded(1, escape_controls(&e)))
}

pub fn lock_write(paths: &Paths, lock: &Lock) -> Result<()> {
    write_atomic(
        &paths.lock_file(),
        registry::lock_to_string(lock).as_bytes(),
        None,
    )
}

// ---- settings (generic table) ----

pub fn load_settings(paths: &Paths) -> Result<toml::Table> {
    let f = paths.settings_file();
    match fs::read_to_string(&f) {
        Ok(t) => toml::from_str(&t).map_err(|e| coded(1, format!("{}: {e}", f.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(coded(1, format!("{}: {e}", f.display()))),
    }
}

pub fn save_settings(paths: &Paths, t: &toml::Table) -> Result<()> {
    let text = toml::to_string(t).map_err(|e| coded(1, format!("palette.toml: {e}")))?;
    write_atomic(&paths.settings_file(), text.as_bytes(), None)
}

fn default_on(t: &toml::Table) -> bool {
    t.get("default")
        .and_then(toml::Value::as_bool)
        .unwrap_or(true)
}

pub(super) fn configured(t: &toml::Table) -> Result<Vec<Marketplace>> {
    let Some(v) = t.get("marketplace") else {
        return Ok(Vec::new());
    };
    let arr = v
        .as_array()
        .ok_or_else(|| coded(1, "palette.toml: marketplace must be [[marketplace]]"))?;
    arr.iter()
        .map(|m| {
            let m: Marketplace = m
                .clone()
                .try_into()
                .map_err(|e| coded(1, format!("palette.toml: marketplace: {e}")))?;
            check_market_name(&m.name).map_err(|e| coded(1, format!("palette.toml: {e}")))?;
            normalize_url(&m.url, allow_file())
                .map_err(|e| coded(1, format!("palette.toml: `{}`: {e}", m.name)))?;
            if let Some(r) = &m.git_ref {
                check_ref(r).map_err(|e| coded(1, e.to_string()))?;
            }
            Ok(m)
        })
        .collect()
}

pub(super) fn set_configured(t: &mut toml::Table, v: &[Marketplace]) -> Result<()> {
    if v.is_empty() {
        t.remove("marketplace");
        return Ok(());
    }
    let arr: Result<Vec<toml::Value>, _> = v.iter().map(toml::Value::try_from).collect();
    t.insert(
        "marketplace".into(),
        toml::Value::Array(arr.map_err(|e| coded(1, e.to_string()))?),
    );
    Ok(())
}

/// `[plugins] enabled`: plain names or `name@market`.
pub fn enabled_list(t: &toml::Table) -> Vec<String> {
    t.get("plugins")
        .and_then(toml::Value::as_table)
        .and_then(|p| p.get("enabled"))
        .and_then(toml::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

pub fn set_enabled(t: &mut toml::Table, list: &[String]) {
    let arr = toml::Value::Array(list.iter().cloned().map(toml::Value::String).collect());
    match t.get_mut("plugins").and_then(toml::Value::as_table_mut) {
        Some(p) => {
            p.insert("enabled".into(), arr);
        }
        None => {
            let mut p = toml::Table::new();
            p.insert("enabled".into(), arr);
            t.insert("plugins".into(), toml::Value::Table(p));
        }
    }
}

/// Does an `enabled` entry name this installed plugin?
pub fn entry_matches(entry: &str, inst: &Installed) -> bool {
    match entry.split_once('@') {
        Some((n, m)) => n == inst.name && m == inst.market,
        None => entry == inst.name,
    }
}

// ---- markets ----

fn default_market() -> Result<Marketplace> {
    let over = std::env::var("MAGIC_PALETTE_DEFAULT_URL")
        .ok()
        .filter(|v| !v.is_empty());
    let (url, git_ref) = match over {
        Some(u) => (u, None),
        None => (DEFAULT_REPO.to_string(), Some("main".to_string())),
    };
    Ok(Marketplace {
        name: "default".into(),
        url: normalize_url(&url, allow_file()).map_err(|e| coded(1, e.to_string()))?,
        git_ref,
    })
}

/// Configured marketplaces in order, then `default` unless `default = false`.
fn markets(t: &toml::Table) -> Result<Vec<Marketplace>> {
    let mut v = configured(t)?;
    if default_on(t) {
        v.push(default_market()?);
    }
    Ok(v)
}

// ---- index ----

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexFile {
    pub schema: u32,
    pub name: String,
    #[serde(default, rename = "plugin")]
    pub plugins: Vec<IndexEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexEntry {
    pub name: String,
    pub path: String,
    pub runtime: String,
    pub summary: String,
    pub version: String,
    pub sha256: String,
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A relative `/`-separated path: no `..`, `.`, empty parts, backslash, control chars.
pub fn valid_rel_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p.chars().any(char::is_control)
        && p.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

pub fn valid_plugin_name(n: &str) -> bool {
    (1..=32).contains(&n.len())
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Parse and validate `palette-index.toml` (schema 1).
pub fn parse_index(text: &str) -> std::result::Result<IndexFile, String> {
    let idx: IndexFile = toml::from_str(text).map_err(|e| format!("{INDEX_FILE}: {e}"))?;
    if idx.schema != 1 {
        return Err(format!(
            "{INDEX_FILE}: schema {} is not supported",
            idx.schema
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for p in &idx.plugins {
        let n = escape_controls(&p.name);
        if !valid_plugin_name(&p.name) {
            return Err(format!("{INDEX_FILE}: bad plugin name {n:?}"));
        }
        if !seen.insert(p.name.as_str()) {
            return Err(format!("{INDEX_FILE}: plugin {n} listed twice"));
        }
        if !valid_rel_path(&p.path) {
            return Err(format!(
                "{INDEX_FILE}: {n}: path must be relative without `..`"
            ));
        }
        if !matches!(p.runtime.as_str(), "declarative" | "exec" | "bundled") {
            return Err(format!("{INDEX_FILE}: {n}: bad runtime"));
        }
        if !is_hex64(&p.sha256) {
            return Err(format!("{INDEX_FILE}: {n}: sha256 is not 64 hex"));
        }
    }
    Ok(idx)
}

/// The plugin dir inside a checkout; no symlink on the way, must be a directory.
pub fn plugin_dir_in(root: &Path, rel: &str) -> Result<PathBuf> {
    let mut p = root.to_path_buf();
    for c in rel.split('/') {
        p.push(c);
        match fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(coded(1, format!("{rel}: symlink refused")));
            }
            Ok(_) => {}
            Err(_) => return Err(coded(1, format!("{rel}: missing in the repo"))),
        }
    }
    if !p.is_dir() {
        return Err(coded(1, format!("{rel}: not a directory")));
    }
    Ok(p)
}

pub(super) struct Checkout {
    pub(super) dir: PathBuf,
    pub(super) sha: String,
    pub(super) index: IndexFile,
}

fn read_index(dir: &Path) -> Result<IndexFile> {
    let p = dir.join(INDEX_FILE);
    if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(coded(1, format!("{INDEX_FILE}: symlink refused")));
    }
    let bytes =
        read_capped(&p).map_err(|_| coded(1, format!("no {INDEX_FILE} in the marketplace")))?;
    let text =
        String::from_utf8(bytes).map_err(|_| coded(1, format!("{INDEX_FILE}: not UTF-8")))?;
    parse_index(&text).map_err(|e| coded(1, escape_controls(&e)))
}

pub(super) fn fetch(paths: &Paths, m: &Marketplace) -> Result<Checkout> {
    let dir = paths.market_src(&m.name);
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent)?;
    }
    let sha = git::sync(
        &dir,
        &m.url,
        m.git_ref.as_deref(),
        DEFAULT_TIMEOUT,
        allow_file(),
    )
    .map_err(git_err)?;
    let index = read_index(&dir)?;
    Ok(Checkout { dir, sha, index })
}

/// Lint a manifest text; prints `<file>: <issue>` lines. `bad` = at least one error.
pub fn lint_text(file: &str, text: &str) -> (Option<Manifest>, bool) {
    match manifest::load(text) {
        Ok((m, issues)) => {
            for i in issues {
                eprintln!("{file}: {}", escape_controls(&i.to_string()));
            }
            (Some(m), false)
        }
        Err(issues) => {
            for i in issues {
                eprintln!("{file}: {}", escape_controls(&i.to_string()));
            }
            (None, true)
        }
    }
}

fn runtime_str(m: &Manifest) -> String {
    format!("{:?}", m.runtime).to_lowercase()
}

/// Do the manifest and its index entry say the same thing?
pub fn entry_mismatch(e: &IndexEntry, m: &Manifest) -> Option<String> {
    if m.name != e.name {
        return Some(format!("manifest name is {:?}", m.name));
    }
    if m.version != e.version || m.summary != e.summary || runtime_str(m) != e.runtime {
        return Some("version/summary/runtime differ from the index entry".into());
    }
    None
}

/// A plugin of a checkout: sha256 = index (else exit 4), manifest lints, matches the entry.
fn check_entry(root: &Path, e: &IndexEntry) -> Result<(PathBuf, Manifest, String)> {
    let dir = plugin_dir_in(root, &e.path)?;
    let sha =
        dir_sha256(&dir).map_err(|m| coded(1, format!("{}: {}", e.path, escape_controls(&m))))?;
    if sha != e.sha256 {
        return Err(coded(
            4,
            format!(
                "{}: sha256 {sha} differs from the index ({})",
                e.path, e.sha256
            ),
        ));
    }
    let file = format!("{}/plugin.toml", e.path);
    let text = fs::read_to_string(dir.join("plugin.toml"))
        .map_err(|err| coded(1, format!("{file}: {err}")))?;
    let (m, bad) = lint_text(&file, &text);
    let Some(m) = m.filter(|_| !bad) else {
        return Err(coded(1, format!("{file}: manifest does not lint")));
    };
    if let Some(why) = entry_mismatch(e, &m) {
        return Err(coded(4, format!("{file}: {}", escape_controls(&why))));
    }
    Ok((dir, m, sha))
}

// ---- marketplace add / list / remove ----

pub(super) fn derive_name(url: &str) -> String {
    let last = url
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("");
    let last = last.strip_suffix(".git").unwrap_or(last);
    last.to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect()
}

fn market_add(
    url: &str,
    name: Option<&str>,
    git_ref: Option<&str>,
    yes: bool,
    paths: &Paths,
) -> Result<()> {
    let url = normalize_url(url, allow_file()).map_err(|e| coded(1, e.to_string()))?;
    let name = name.map_or_else(|| derive_name(&url), str::to_string);
    if let Some(r) = git_ref {
        check_ref(r).map_err(|e| coded(1, e.to_string()))?;
    }
    check_market_name(&name).map_err(|e| coded(1, e.to_string()))?;
    let mut settings = load_settings(paths)?;
    let mut list = configured(&settings)?;
    if list.iter().any(|m| m.name == name) {
        return Err(coded(1, format!("marketplace `{name}` already exists")));
    }
    let m = Marketplace {
        name: name.clone(),
        url,
        git_ref: git_ref.map(String::from),
    };
    let co = match fetch(paths, &m) {
        Ok(c) => c,
        Err(e) => {
            let _ = fs::remove_dir_all(paths.market_src(&name));
            return Err(e);
        }
    };
    let names: Vec<String> = co
        .index
        .plugins
        .iter()
        .map(|p| escape_controls(&p.name))
        .collect();
    eprintln!(
        "marketplace {name}\n  url     {}\n  ref     {}\n  commit  {}\n  index   {}\n  plugins {}",
        m.url,
        m.git_ref.as_deref().unwrap_or("HEAD"),
        co.sha,
        escape_controls(&co.index.name),
        names.join(", ")
    );
    if let Err(e) = consent::confirm(yes, &format!("Add marketplace {name}?")) {
        let _ = fs::remove_dir_all(paths.market_src(&name));
        return Err(e);
    }
    let mut lock = lock_read(paths)?;
    lock.market.insert(
        name.clone(),
        MarketLock {
            url: m.url.clone(),
            git_ref: m.git_ref.clone(),
            commit: co.sha.clone(),
        },
    );
    list.push(m);
    set_configured(&mut settings, &list)?;
    save_settings(paths, &settings)?;
    lock_write(paths, &lock)?;
    eprintln!("added marketplace {name}");
    Ok(())
}

fn market_list(paths: &Paths) -> Result<()> {
    for m in markets(&load_settings(paths)?)? {
        println!(
            "{}\t{}\t{}",
            m.name,
            m.url,
            m.git_ref.as_deref().unwrap_or("HEAD")
        );
    }
    Ok(())
}

fn market_remove(name: &str, paths: &Paths) -> Result<()> {
    let mut settings = load_settings(paths)?;
    if name == "default" {
        if !default_on(&settings) {
            return Err(coded(1, "the default marketplace is already disabled"));
        }
        settings.insert("default".into(), toml::Value::Boolean(false));
    } else {
        let mut list = configured(&settings)?;
        let before = list.len();
        list.retain(|m| m.name != name);
        if list.len() == before {
            return Err(coded(
                1,
                format!("no marketplace `{}`", escape_controls(name)),
            ));
        }
        set_configured(&mut settings, &list)?;
    }
    save_settings(paths, &settings)?;
    if let Ok(mut lock) = lock_read(paths)
        && lock.market.remove(name).is_some()
    {
        lock_write(paths, &lock)?;
    }
    let _ = fs::remove_dir_all(paths.market_src(name));
    eprintln!("removed marketplace {name}; installed plugins stay (magic palette plugin remove)");
    Ok(())
}

// ---- install / update ----

/// `name[@market]`.
pub fn parse_spec(s: &str) -> Result<(String, Option<String>)> {
    let (n, m) = match s.split_once('@') {
        Some((n, m)) => (n, Some(m)),
        None => (s, None),
    };
    if !valid_plugin_name(n) {
        return Err(coded(
            2,
            format!("invalid plugin name {:?}", escape_controls(n)),
        ));
    }
    if let Some(m) = m
        && m != "default"
        && check_market_name(m).is_err()
    {
        return Err(coded(
            2,
            format!("invalid marketplace name {:?}", escape_controls(m)),
        ));
    }
    Ok((n.to_string(), m.map(String::from)))
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let ft = e.file_type()?;
        let to = dst.join(e.file_name());
        if ft.is_dir() {
            copy_tree(&e.path(), &to)?;
        } else if ft.is_file() {
            fs::copy(e.path(), &to)?; // keeps the mode (the exec bit is part of the sha256)
        } else {
            return Err(std::io::Error::other(format!(
                "{}: not a regular file",
                e.path().display()
            )));
        }
    }
    Ok(())
}

/// Copy `src` to a sibling tmp dir, then swap it in with renames.
fn install_dir(src: &Path, target: &Path, sha: &str) -> Result<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let base = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let pid = std::process::id();
    let tmp = parent.join(format!(".{base}.tmp-{pid}"));
    let old = parent.join(format!(".{base}.old-{pid}"));
    let _ = fs::remove_dir_all(&tmp);
    let _ = fs::remove_dir_all(&old);
    if let Err(e) = copy_tree(src, &tmp) {
        let _ = fs::remove_dir_all(&tmp);
        return Err(coded(1, format!("copy failed: {e}")));
    }
    // Check the copy before touching the current install.
    match dir_sha256(&tmp) {
        Ok(got) if got == sha => {}
        Ok(got) => {
            let _ = fs::remove_dir_all(&tmp);
            return Err(coded(4, format!("copied files hash to {got}, want {sha}")));
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp);
            return Err(coded(4, escape_controls(&e)));
        }
    }
    let had = target.exists();
    if had {
        fs::rename(target, &old)?;
    }
    if let Err(e) = fs::rename(&tmp, target) {
        if had {
            let _ = fs::rename(&old, target);
        }
        let _ = fs::remove_dir_all(&tmp);
        return Err(coded(1, format!("install failed: {e}")));
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

pub(super) enum Applied {
    Current,
    Done,
}

/// Verify, show consent + diff, confirm, copy, lock. Shared by install and update.
pub(super) fn apply(
    paths: &Paths,
    m: &Marketplace,
    co: &Checkout,
    e: &IndexEntry,
    yes: bool,
    verb: &str,
) -> Result<Applied> {
    let (dir, man, sha) = check_entry(&co.dir, e)?;
    let key = lock_key(&e.name, &m.name);
    let target = paths.plugin_install(&m.name, &e.name);
    let mut lock = lock_read(paths)?;
    let entry = LockEntry {
        url: m.url.clone(),
        commit: co.sha.clone(),
        sha256: sha.clone(),
    };
    if lock.plugin.get(&key) == Some(&entry) && dir_sha256(&target).ok().as_deref() == Some(&sha) {
        return Ok(Applied::Current);
    }
    let diff = if target.exists() {
        git::diff_files(&target, &dir, DEFAULT_TIMEOUT).map_err(git_err)?
    } else {
        String::new()
    };
    eprint!(
        "{}",
        consent::text(&Consent {
            key: &key,
            manifest: &man,
            url: &m.url,
            commit: &co.sha,
            sha256: &sha,
            diff: &diff,
        })
    );
    consent::confirm(yes, &format!("{verb} {key}?"))?;
    install_dir(&dir, &target, &sha)?;
    lock.plugin.insert(key, entry);
    lock_write(paths, &lock)?;
    Ok(Applied::Done)
}

fn install(spec: &str, yes: bool, paths: &Paths) -> Result<()> {
    let (name, market) = parse_spec(spec)?;
    let settings = load_settings(paths)?;
    let all = markets(&settings)?;
    let explicit = market.is_some();
    let cands: Vec<&Marketplace> = match &market {
        Some(n) => {
            let v: Vec<_> = all.iter().filter(|m| &m.name == n).collect();
            if v.is_empty() {
                return Err(coded(1, format!("no marketplace `{n}`")));
            }
            v
        }
        None => all.iter().collect(),
    };
    let mut failed = Vec::new();
    for m in cands {
        let co = match fetch(paths, m) {
            Ok(c) => c,
            Err(e) if !explicit => {
                eprintln!("note: marketplace {}: {e}", m.name);
                failed.push(m.name.clone());
                continue;
            }
            Err(e) => return Err(e),
        };
        let Some(e) = co.index.plugins.iter().find(|p| p.name == name) else {
            continue;
        };
        return match apply(paths, m, &co, e, yes, "Install")? {
            Applied::Current => {
                eprintln!(
                    "{} is already installed at {}",
                    lock_key(&name, &m.name),
                    co.sha
                );
                Ok(())
            }
            Applied::Done => {
                eprintln!("installed {} (disabled)", lock_key(&name, &m.name));
                eprintln!("enable it with: magic palette plugin enable {name}");
                Ok(())
            }
        };
    }
    if !failed.is_empty() {
        return Err(coded(
            1,
            format!(
                "marketplace {} could not be fetched, so {name} may exist there: use {name}@<market>",
                failed.join(", ")
            ),
        ));
    }
    Err(coded(3, format!("no plugin {name} in any marketplace")))
}

fn update(name: Option<&str>, yes: bool, paths: &Paths) -> Result<()> {
    let want = name.map(parse_spec).transpose()?;
    let lock = lock_read(paths)?;
    let mut by_market: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for k in lock.plugin.keys() {
        if let Some((n, m)) = k.split_once('@')
            && want
                .as_ref()
                .is_none_or(|(wn, wm)| wn == n && wm.as_deref().is_none_or(|x| x == m))
        {
            by_market.entry(m.into()).or_default().push(n.into());
        }
    }
    if by_market.is_empty() {
        return match want {
            Some((n, _)) => Err(coded(3, format!("{n} is not installed"))),
            None => {
                eprintln!("nothing installed");
                Ok(())
            }
        };
    }
    let all = markets(&load_settings(paths)?)?;
    for (mname, names) in by_market {
        let Some(m) = all.iter().find(|m| m.name == mname) else {
            eprintln!(
                "note: marketplace {mname} is not configured; skipping {}",
                names.join(", ")
            );
            continue;
        };
        let co = fetch(paths, m)?;
        for n in names {
            let key = lock_key(&n, &mname);
            let Some(e) = co.index.plugins.iter().find(|p| p.name == n) else {
                eprintln!("note: {key} is no longer in the marketplace; skipped");
                continue;
            };
            match apply(paths, m, &co, e, yes, "Update")? {
                Applied::Current => eprintln!("{key} is up to date"),
                Applied::Done => eprintln!("updated {key}"),
            }
        }
    }
    Ok(())
}

/// The installed plugin `spec` names (`name[@market]`).
pub fn resolve_installed(paths: &Paths, spec: &str) -> Result<Installed> {
    let (name, market) = parse_spec(spec)?;
    let all = registry::installed(paths).map_err(|e| coded(1, escape_controls(&e)))?;
    let hits: Vec<Installed> = all
        .into_iter()
        .filter(|i| i.name == name && market.as_deref().is_none_or(|m| m == i.market))
        .collect();
    match hits.len() {
        0 => Err(coded(1, format!("{name} is not installed"))),
        1 => Ok(hits.into_iter().next().unwrap_or_else(|| unreachable!())),
        _ => Err(coded(
            1,
            format!(
                "{name} is installed from {}: use {name}@<market>",
                hits.iter()
                    .map(|i| i.market.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

pub fn dispatch(a: Action, yes: bool) -> Result<()> {
    let paths = Paths::from_env();
    match a {
        Action::MarketAdd { url, name, git_ref } => {
            market_add(&url, name.as_deref(), git_ref.as_deref(), yes, &paths)
        }
        Action::MarketList => market_list(&paths),
        Action::MarketRemove(n) => market_remove(&n, &paths),
        Action::PluginAdd {
            spec,
            name,
            git_ref,
            restart,
        } => super::add::run(
            &spec,
            name.as_deref(),
            git_ref.as_deref(),
            restart,
            yes,
            &paths,
        ),
        Action::UsageSetup { accounts, force } => {
            super::usage::setup(&accounts, force, yes, &paths)
        }
        Action::UsageStatus => super::usage::status(&paths),
        Action::PluginInstall(s) => install(&s, yes, &paths),
        Action::PluginUpdate(n) => update(n.as_deref(), yes, &paths),
        Action::PluginRemove(n) => plugin_cli::remove(&n, &paths),
        Action::PluginEnable(n) => plugin_cli::enable(&n, &paths),
        Action::PluginDisable(n) => plugin_cli::disable(&n, &paths),
        Action::PluginList => plugin_cli::list(&paths),
        Action::PluginLint(d) => plugin_cli::lint(d.as_deref()),
        Action::PluginRun { name, argv } => plugin_cli::run(&name, &argv, &paths),
        _ => Err(coded(1, "not a marketplace or plugin command")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    fn idx(extra: &str) -> String {
        format!(
            "schema = 1\nname = \"m\"\n[[plugin]]\nname = \"a\"\npath = \"plugins/a\"\nruntime = \"exec\"\nsummary = \"s\"\nversion = \"1\"\nsha256 = \"{SHA}\"\n{extra}"
        )
    }

    #[test]
    fn rel_paths() {
        for ok in ["plugins/a", "a"] {
            assert!(valid_rel_path(ok), "{ok}");
        }
        for bad in ["", "/a", "../a", "a/../b", "a//b", "./a", "a\\b", "a/."] {
            assert!(!valid_rel_path(bad), "{bad}");
        }
    }

    #[test]
    fn index_validation() {
        assert!(parse_index(&idx("")).is_ok());
        assert!(parse_index(&idx("").replace("plugins/a", "../a")).is_err());
        assert!(parse_index(&idx("").replace("exec", "wasm")).is_err());
        assert!(parse_index(&idx("").replace(SHA, "abc")).is_err());
        assert!(parse_index(&idx("").replace("schema = 1", "schema = 2")).is_err());
        assert!(parse_index(&idx("junk = 1\n")).is_err());
        let dup = idx("") + &idx("").replace("schema = 1\nname = \"m\"\n", "");
        assert!(parse_index(&dup).is_err());
    }

    #[test]
    fn specs_and_names() {
        assert_eq!(parse_spec("a-b").unwrap(), ("a-b".into(), None));
        assert_eq!(
            parse_spec("a@default").unwrap(),
            ("a".into(), Some("default".into()))
        );
        assert!(parse_spec("A").is_err());
        assert!(parse_spec("a@-x").is_err());
        assert_eq!(derive_name("/tmp/x/Bare.git"), "bare");
        assert_eq!(derive_name("https://github.com/acme/plugs.git"), "plugs");
    }

    #[test]
    fn settings_keep_other_keys() {
        let mut t: toml::Table = toml::from_str("theme = \"x\"\n[plugins]\nother = 1\n").unwrap();
        set_enabled(&mut t, &["a".into(), "b@m".into()]);
        assert_eq!(enabled_list(&t), vec!["a", "b@m"]);
        assert_eq!(t["theme"].as_str(), Some("x"));
        assert_eq!(t["plugins"]["other"].as_integer(), Some(1));
        assert!(default_on(&t));
    }
}
