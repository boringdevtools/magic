//! `magic config`: the settings of cospace and magic in a private git repository, in step on every
//! computer. A sync commits what is here, merges what others changed and writes it back, so what it
//! replaces is always in the history (or, if it was never committed, in a backup folder).

mod bring;
pub(super) mod files;
mod repo;

use crate::cmd::common::{self, have, usage_error};
use crate::cmd::teach::store::write_atomic;
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use files::{File, Places, Scan, Settings};
use repo::Repo;
use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const TARGET: &str = "default.target";
const CONFLICT: i32 = 4;
/// So often a running watch asks for changes of other computers.
const FETCH_EVERY: u64 = 600;

#[derive(Parser)]
#[command(
    name = "magic config",
    about = "Keep the settings of cospace and magic in a private repository of yours",
    after_help = "It takes ~/.config/cospace, ~/.config/magic and the favorites of eee, and what you `add`.\n\
Files that look like they hold a secret stay out; keep secrets in `ee`.\n\
Exit: 0 ok, 1 error, 2 usage, 4 changed on two computers (choose with --use)."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Sub,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Side {
    /// As it is on this computer
    Computer,
    /// As it is in the repository
    Repo,
}

#[derive(Subcommand)]
enum Sub {
    /// Begin: create or take the repository, sync, and keep it in step from then on
    Init {
        /// NAME, OWNER/NAME on GitHub, or the address of any git repository
        #[arg(default_value = "my-config")]
        repo: String,
        /// Which files win if both have some
        #[arg(long = "use", value_name = "SIDE")]
        side: Option<Side>,
        /// Create the repository without asking
        #[arg(long, short)]
        yes: bool,
        /// Do not start the service that syncs by itself
        #[arg(long)]
        no_watch: bool,
    },
    /// Sync now
    Sync {
        /// Which files win where both changed the same lines
        #[arg(long = "use", value_name = "SIDE")]
        side: Option<Side>,
        /// Also remove most of the files from the repository, if they are gone here
        #[arg(long)]
        deletions: bool,
    },
    /// Show the repository, what is in it, what is not in step and what stays out
    Status,
    /// Keep more files or folders, such as ~/.zshrc
    Add {
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Leave files or folders out; they stay on every computer
    Remove {
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Take a file although it looks like it holds a secret
    Allow {
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Write files as they were at the last sync; without PATH all of them
    Restore { paths: Vec<String> },
    /// Sync at every change (the service runs this)
    Watch,
    /// Start the service that syncs by itself
    Install,
    /// Stop and remove it
    Uninstall,
}

fn base(var: &str, below: &str) -> PathBuf {
    match std::env::var(var) {
        Ok(dir) if dir.starts_with('/') => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(below),
    }
}

fn places() -> Places {
    Places {
        home: PathBuf::from(std::env::var("HOME").unwrap_or_default()),
        config: base("XDG_CONFIG_HOME", ".config"),
    }
}

fn clone_dir() -> PathBuf {
    base("XDG_DATA_HOME", ".local/share").join("magic/config")
}

fn open() -> Result<Repo> {
    let dir = clone_dir();
    if !dir.join(".git").is_dir() {
        bail!("not set up yet\n  fix: magic config init");
    }
    Ok(Repo { dir })
}

/// One sync at a time, also beside the service. Held until it is dropped.
fn lock() -> Result<std::fs::File> {
    let path = common::state_file("config/lock");
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
    let file = std::fs::File::create(path)?;
    file.lock()?;
    Ok(file)
}

pub fn run(args: Vec<String>) -> Result<()> {
    let argv = std::iter::once("magic config".to_owned()).chain(args);
    let cli = Cli::parse_from(argv);
    match cli.cmd {
        Sub::Init {
            repo,
            side,
            yes,
            no_watch,
        } => init(&repo, side, yes, no_watch),
        Sub::Sync { side, deletions } => {
            let repo = open()?;
            let _lock = lock()?;
            finish(sync(&repo, &places(), side, deletions)?)
        }
        Sub::Status => status(),
        Sub::Add { paths } => change(&paths, Change::Add),
        Sub::Remove { paths } => change(&paths, Change::Remove),
        Sub::Allow { paths } => change(&paths, Change::Allow),
        Sub::Restore { paths } => restore(&paths),
        Sub::Watch => watch(),
        Sub::Install => {
            open()?;
            common::install_watch("config", TARGET)
        }
        Sub::Uninstall => common::uninstall_watch("config"),
    }
}

// --- sync ---

#[derive(Default)]
struct Done {
    /// This computer changed them.
    sent: Vec<String>,
    /// Others changed them.
    written: Vec<String>,
    held: BTreeMap<String, &'static str>,
    /// Pictures that were copied beside the config.
    brought: Vec<String>,
    /// Files that were replaced without being in the history.
    saved: Option<PathBuf>,
    offline: Option<String>,
}

enum Synced {
    Done(Done),
    /// Both sides changed the same lines of these; nothing was written.
    Conflict(Vec<String>),
}

fn file(path: &Path) -> Result<Option<File>> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(File {
            bytes: std::fs::read(path)?,
            exec: meta.permissions().mode() & 0o100 != 0,
        })),
        Ok(_) => bail!("{} is not a file", path.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| path.display().to_string()),
    }
}

/// Files below `config/` and `home/` in the working tree of the repository.
fn tracked(repo: &Repo) -> Result<Vec<String>> {
    repo.list(&["ls-files", "-z", "--", "config", "home"])
}

/// Brings the working tree to what is on this computer.
fn collect(repo: &Repo, places: &Places, scan: &Scan, deletions: bool) -> Result<()> {
    let settings = Settings::load(&repo.dir)?;
    let tracked = tracked(repo)?;
    let (mine, others): (Vec<_>, Vec<_>) = tracked
        .iter()
        .partition(|name| places.managed(&settings, name));
    let gone: Vec<_> = mine
        .iter()
        .filter(|n| !scan.files.contains_key(**n) && !scan.held.contains_key(**n))
        .collect();
    if !deletions && gone.len() > 3 && gone.len() * 2 >= mine.len() {
        bail!(
            "{} of {} files are gone from this computer, so nothing was synced\n  \
             bring them back: magic config restore\n  \
             or remove them everywhere: magic config sync --deletions",
            gone.len(),
            mine.len()
        );
    }
    for name in gone.into_iter().copied().chain(others) {
        std::fs::remove_file(repo.dir.join(name)).ok();
    }
    for (name, new) in &scan.files {
        let to = repo.dir.join(name);
        if file(&to).ok().flatten().as_ref() == Some(new) {
            continue;
        }
        let mode = if new.exec { 0o755 } else { 0o644 };
        write_atomic(&to, &new.bytes, Some(mode))?;
    }
    Ok(())
}

fn names(paths: &[String]) -> String {
    let short: Vec<_> = paths
        .iter()
        .take(3)
        .map(|p| p.rsplit('/').next().unwrap_or(p))
        .collect();
    match paths.len() {
        0..=3 => short.join(", "),
        n => format!("{} and {} more", short.join(", "), n - 3),
    }
}

/// Files that are not TOML any more after git has put two versions together.
fn broken(repo: &Repo, mine: &str, theirs: &str) -> Result<Vec<String>> {
    let differs = |from: &str| {
        repo.list(&[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            from,
        ])
    };
    let theirs = differs(theirs)?;
    let mut both = differs(mine)?;
    both.retain(|p| p.ends_with(".toml") && theirs.contains(p));
    both.retain(|p| {
        std::fs::read_to_string(repo.dir.join(p)).is_ok_and(|t| t.parse::<toml::Table>().is_err())
    });
    Ok(both)
}

/// Puts the remote's commits on top of ours; the conflicts if there are any and no `side`.
fn merge(repo: &Repo, theirs: &str, side: Option<Side>) -> Result<Vec<String>> {
    let mine = repo.head()?.context("no commit yet")?;
    if repo.has(&mine, theirs)? {
        return Ok(Vec::new());
    }
    if repo.has(theirs, &mine)? {
        repo.git(&["merge", "--ff-only", "--quiet", theirs])?;
        return Ok(Vec::new());
    }
    let out = repo.try_git(&["merge", "--no-commit", "--no-ff", "--quiet", theirs])?;
    let unmerged = ["diff", "--name-only", "--diff-filter=U", "-z"];
    let mut conflicts = repo.list(&unmerged)?;
    if out.code != Some(0) && conflicts.is_empty() {
        repo.try_git(&["merge", "--abort"])?;
        bail!("git merge: {}{}", out.stderr.trim(), out.stdout.trim());
    }
    conflicts.extend(broken(repo, &mine, theirs)?);
    conflicts.sort();
    conflicts.dedup();
    let from = match side {
        _ if conflicts.is_empty() => theirs,
        Some(Side::Computer) => &mine,
        Some(Side::Repo) => theirs,
        None => {
            repo.git(&["reset", "--hard", "--quiet", &mine])?;
            return Ok(conflicts);
        }
    };
    for path in &conflicts {
        repo.take(from, path)?;
    }
    repo.commit_staged("merge")?;
    Ok(Vec::new())
}

struct Applied {
    written: Vec<String>,
    held: Vec<String>,
    saved: Option<PathBuf>,
}

/// Writes the working tree to this computer. `known` is what the history has of it: anything else
/// that would be replaced is copied to a backup folder first.
fn apply(
    repo: &Repo,
    places: &Places,
    known: &Scan,
    wanted: impl Fn(&str) -> bool,
) -> Result<Applied> {
    let settings = Settings::load(&repo.dir)?;
    let tracked = tracked(repo)?;
    let mut done = Applied {
        written: Vec::new(),
        held: Vec::new(),
        saved: None,
    };
    let mut save = |name: &str, old: &File| -> Result<()> {
        let dir = done.saved.get_or_insert_with(|| {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            let stamp = now.map_or(0, |t| t.as_millis());
            common::state_file(&format!("config/before-{stamp}"))
        });
        write_atomic(&dir.join(name), &old.bytes, Some(0o600))
    };
    for name in tracked.iter().filter(|n| wanted(n)) {
        let Some(path) = places
            .to_home(name)
            .filter(|_| places.managed(&settings, name))
        else {
            continue;
        };
        let Some(new) = file(&repo.dir.join(name))? else {
            continue;
        };
        let old = file(&path)?;
        if old.as_ref() == Some(&new) {
            continue;
        }
        if known.held.contains_key(name) {
            done.held.push(name.clone());
            continue;
        }
        if let Some(old) = &old
            && known.files.get(name) != Some(old)
        {
            save(name, old)?;
        }
        // A link, for example into dotfiles, stays one.
        let to = path.canonicalize().unwrap_or(path);
        let mode = std::fs::metadata(&to).map_or(0o600, |m| m.permissions().mode() & 0o777);
        let mode = if new.exec {
            mode | 0o100
        } else {
            mode & !0o111
        };
        write_atomic(&to, &new.bytes, Some(mode))?;
        done.written.push(name.clone());
    }
    for (name, old) in &known.files {
        if tracked.contains(name) || !places.managed(&settings, name) || !wanted(name) {
            continue;
        }
        if let Some(path) = places.to_home(name)
            && file(&path)?.as_ref() == Some(old)
        {
            std::fs::remove_file(&path)?;
            done.written.push(name.clone());
        }
    }
    Ok(done)
}

/// Lets running programs take over new settings; magic's own read theirs again by themselves.
fn reload(written: &[String]) {
    if written.iter().any(|p| p.starts_with("config/cospace/")) && have("cospace") {
        _ = Command::new("cospace")
            .args(["ctl", "reload"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn sync(repo: &Repo, places: &Places, side: Option<Side>, deletions: bool) -> Result<Synced> {
    let host = sysinfo::System::host_name().unwrap_or_else(|_| "computer".into());
    let unfinished = repo.dir.join(".git/magic-applying");
    if let Ok(before) = std::fs::read_to_string(&unfinished) {
        // Interrupted between the merge and the last file written: from the start. What was
        // written already is the same change on both sides then.
        repo.git(&["reset", "--hard", "--quiet", before.trim()])?;
        std::fs::remove_file(&unfinished)?;
    }
    let mut done = Done::default();
    for _ in 0..3 {
        let settings = Settings::load(&repo.dir)?;
        let mut scan = places.scan(&settings)?;
        let brought = bring::bring(places, &settings, &scan)?;
        if !brought.files.is_empty() {
            reload(&brought.files);
            done.brought.extend(brought.said);
            scan = places.scan(&settings)?;
        }
        collect(repo, places, &scan, deletions)?;
        let mut sent = Vec::new();
        repo.commit(|changed| format!("{host}: {}", names(changed)))?
            .then(|| -> Result<()> {
                let args = [
                    "show",
                    "--name-only",
                    "--no-renames",
                    "--format=",
                    "-z",
                    "HEAD",
                ];
                sent = repo.list(&args)?;
                Ok(())
            })
            .transpose()?;
        done.sent.append(&mut sent);
        let Some(mine) = repo.head()? else {
            bail!("no settings of cospace or magic here yet");
        };
        let fetched = repo.try_git(&["fetch", "--quiet", "--prune", "--no-tags", "origin"])?;
        if fetched.code != Some(0) {
            done.offline = Some(fetched.stderr.trim().to_owned());
        } else if let Some(theirs) = repo.remote()? {
            std::fs::write(&unfinished, &mine)?;
            let conflicts = merge(repo, &theirs, side)?;
            if !conflicts.is_empty() {
                std::fs::remove_file(&unfinished)?;
                return Ok(Synced::Conflict(conflicts));
            }
        }
        let applied = apply(repo, places, &scan, |_| true)?;
        std::fs::remove_file(&unfinished).ok();
        reload(&applied.written);
        done.written.extend(applied.written);
        done.saved = done.saved.or(applied.saved);
        done.held = scan.held;
        if done.offline.is_some() || repo.remote()? == repo.head()? {
            return Ok(Synced::Done(done));
        }
        let to = format!("HEAD:refs/heads/{}", repo.branch()?);
        let pushed = repo.try_git(&["push", "--quiet", "origin", &to])?;
        if pushed.code == Some(0) {
            return Ok(Synced::Done(done));
        }
        // Another computer was faster: take its commit and try again.
        if !pushed.stderr.contains("[rejected]") && !pushed.stderr.contains("cannot lock ref") {
            done.offline = Some(pushed.stderr.trim().to_owned());
            return Ok(Synced::Done(done));
        }
    }
    bail!("the repository keeps changing, try again in a moment");
}

fn finish(result: Synced) -> Result<()> {
    let places = places();
    match result {
        Synced::Conflict(paths) => {
            eprintln!("magic config: changed here and on another computer:");
            for path in &paths {
                eprintln!("  {}", places.shown(path));
            }
            eprintln!(
                "nothing was written. Choose whose version of these files counts:\n  \
                 magic config sync --use computer   this computer's\n  \
                 magic config sync --use repo       the other one's\n\
                 The version that loses stays in the history of the repository."
            );
            std::process::exit(CONFLICT);
        }
        Synced::Done(done) => {
            for line in &done.brought {
                println!("{line}");
            }
            for path in &done.sent {
                println!("saved    {}", places.shown(path));
            }
            for path in &done.written {
                println!("updated  {}", places.shown(path));
            }
            for (path, why) in &done.held {
                println!("left out {}: {why}", places.shown(path));
            }
            if let Some(dir) = &done.saved {
                println!("what was replaced here is in {}", dir.display());
            }
            if let Some(why) = &done.offline {
                bail!("saved on this computer only, the repository did not answer: {why}");
            }
            if done.sent.is_empty() && done.written.is_empty() {
                println!("in step");
            }
            Ok(())
        }
    }
}

// --- the other commands ---

enum Change {
    Add,
    Remove,
    Allow,
}

fn change(paths: &[String], what: Change) -> Result<()> {
    let repo = open()?;
    let _lock = lock()?;
    let places = places();
    let cwd = std::env::current_dir()?;
    let mut settings = Settings::load(&repo.dir)?;
    for arg in paths {
        let name = places
            .argument(arg, &cwd)
            .unwrap_or_else(|e| usage_error("magic config", &e.to_string()));
        let shown = places.shown(&name);
        match what {
            Change::Add => {
                if Places::forbidden(&name) {
                    usage_error(
                        "magic config",
                        &format!("{shown} has keys or secrets, it never goes into the repository"),
                    );
                }
                if !places.to_home(&name).is_some_and(|p| p.exists()) {
                    usage_error("magic config", &format!("{shown} does not exist"));
                }
                settings.exclude.retain(|p| *p != shown);
                if !places.managed(&settings, &name) {
                    settings.paths.push(shown.clone());
                }
                if !places.managed(&settings, &name) {
                    usage_error(
                        "magic config",
                        &format!("{shown} stays out: a generated file, a leftover or excluded"),
                    );
                }
            }
            Change::Remove => {
                if !places.managed(&settings, &name) {
                    usage_error("magic config", &format!("{shown} is not part of it"));
                }
                settings.paths.retain(|p| *p != shown);
                if places.managed(&settings, &name) {
                    settings.exclude.push(shown);
                }
            }
            Change::Allow => {
                if !places.managed(&settings, &name) {
                    usage_error(
                        "magic config",
                        &format!("{shown} is not part of it: add it first"),
                    );
                }
                if !settings.allow.contains(&shown) {
                    settings.allow.push(shown);
                }
            }
        }
    }
    settings.save(&repo.dir)?;
    finish(sync(&repo, &places, None, false)?)
}

fn restore(paths: &[String]) -> Result<()> {
    let repo = open()?;
    let _lock = lock()?;
    let places = places();
    let cwd = std::env::current_dir()?;
    let tracked = tracked(&repo)?;
    let mut wanted = Vec::new();
    for arg in paths {
        let name = places
            .argument(arg, &cwd)
            .unwrap_or_else(|e| usage_error("magic config", &e.to_string()));
        let inside = format!("{name}/");
        if !tracked.iter().any(|t| *t == name || t.starts_with(&inside)) {
            usage_error("magic config", &format!("{arg} is not in the repository"));
        }
        wanted.push((name, inside));
    }
    let done = apply(&repo, &places, &Scan::default(), |t| {
        wanted.is_empty()
            || wanted
                .iter()
                .any(|(n, inside)| t == n || t.starts_with(inside))
    })?;
    reload(&done.written);
    for path in &done.written {
        println!("updated  {}", places.shown(path));
    }
    match &done.saved {
        Some(dir) => println!("what was replaced here is in {}", dir.display()),
        None if done.written.is_empty() => println!("nothing to restore"),
        None => {}
    }
    Ok(())
}

fn status() -> Result<()> {
    let repo = open()?;
    let _lock = lock()?;
    let places = places();
    let scan = places.scan(&Settings::load(&repo.dir)?)?;
    let url = repo.url()?;
    let private = match github(&url).map(|name| visibility(&name)) {
        Some(Ok(Some(what))) => format!(" ({what})"),
        _ => String::new(),
    };
    println!("repository  {url}{private}");
    let last = repo
        .git(&["log", "-1", "--format=%cr: %s"])
        .unwrap_or_default();
    println!("last change {}", last.trim());
    println!("files       {}", scan.files.len());
    let service = if common::watch_installed("config") {
        "syncs by itself"
    } else {
        "only syncs when you say so; `magic config install` changes that"
    };
    println!("service     {service}");
    for (name, new) in &scan.files {
        if file(&repo.dir.join(name))?.as_ref() != Some(new) {
            println!("changed     {}", places.shown(name));
        }
    }
    if repo.remote()? != repo.head()? {
        println!("not sent to the repository yet: magic config sync");
    }
    for (name, why) in &scan.held {
        println!("left out    {}: {why}", places.shown(name));
    }
    for line in bring::missing(&places, &scan) {
        println!("not kept    {line}");
    }
    if private == " (public)" {
        bail!("this repository is public: make it private in its settings on GitHub");
    }
    Ok(())
}

// --- init ---

/// `owner/name` of a GitHub address.
fn github(url: &str) -> Option<String> {
    let rest = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|start| url.strip_prefix(start))?;
    let name = rest.trim_end_matches('/').trim_end_matches(".git");
    (name.split('/').count() == 2).then(|| name.to_owned())
}

/// `private`, `public` or `internal`; `None` if there is no such repository.
fn visibility(name: &str) -> Result<Option<String>> {
    let out = Command::new("gh")
        .args(["api", &format!("repos/{name}"), "--jq", ".visibility"])
        .stdin(Stdio::null())
        .output()
        .context("cannot run gh")?;
    if out.status.success() {
        return Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_owned()));
    }
    let why = String::from_utf8_lossy(&out.stderr);
    if why.contains("HTTP 404") {
        return Ok(None);
    }
    bail!("GitHub: {}\n  fix: gh auth login", why.trim());
}

fn ask(question: &str) -> bool {
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return false;
    }
    eprint!("{question} [y/N] ");
    _ = std::io::stderr().flush();
    let mut line = String::new();
    _ = std::io::stdin().read_line(&mut line);
    matches!(line.trim().to_lowercase().as_str(), "y" | "yes")
}

/// The address to clone, after the repository is there and private.
fn address(repo: &str, yes: bool) -> Result<String> {
    let url = repo.contains("://") || repo.starts_with("git@") || repo.starts_with('/');
    let name = match github(repo) {
        Some(name) => name,
        None if url => {
            eprintln!("magic config: cannot see who may read {repo}: make sure that only you can");
            return Ok(repo.to_owned());
        }
        None => {
            let ok = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c);
            if repo.starts_with(['-', '/']) || repo.split('/').count() > 2 || !repo.chars().all(ok)
            {
                usage_error("magic config", &format!("no repository: {repo}"));
            }
            if repo.contains('/') {
                repo.to_owned()
            } else {
                let out = Command::new("gh")
                    .args(["api", "user", "--jq", ".login"])
                    .stdin(Stdio::null())
                    .output()
                    .context("this needs the GitHub CLI: sudo dnf install gh")?;
                let login = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !out.status.success() || login.is_empty() {
                    bail!("not signed in to GitHub\n  fix: gh auth login");
                }
                format!("{login}/{repo}")
            }
        }
    };
    match visibility(&name)?.as_deref() {
        Some("private") => {}
        Some(what) => bail!("{name} is {what}: your settings need a private repository"),
        None => {
            if !yes && !ask(&format!("Create the private repository {name} on GitHub?")) {
                usage_error(
                    "magic config",
                    &format!("{name} does not exist; --yes creates it"),
                );
            }
            let out = Command::new("gh")
                .args(["repo", "create", &name, "--private"])
                .args(["--description", "My settings, kept by magic config"])
                .stdin(Stdio::null())
                .output()?;
            if !out.status.success() {
                bail!("gh: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
            println!("created {name} (private)");
        }
    }
    Ok(if url {
        repo.to_owned()
    } else {
        format!("https://github.com/{name}.git")
    })
}

const README: &str = "# My settings\n\nKept by `magic config`: `config/` is `~/.config`, `home/` the rest of the home directory.\n\n\
On a new computer, with magic and the GitHub CLI installed:\n\n```bash\nmagic config init OWNER/NAME --use repo\n```\n";

fn init(repo: &str, side: Option<Side>, yes: bool, no_watch: bool) -> Result<()> {
    let _lock = lock()?;
    let dir = clone_dir();
    if dir.join(".git").is_dir() {
        let url = Repo { dir }.url()?;
        bail!("already set up with {url}\n  see: magic config status");
    }
    let url = address(repo, yes)?;
    // Beside its place first: an init that stops halfway leaves nothing behind.
    let parent = dir.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(parent)?;
    let temp = tempfile::Builder::new()
        .prefix(".config-")
        .tempdir_in(parent)?;
    let fresh = Repo::clone(&url, &temp.path().join("config"))?;
    let places = places();
    let scan = places.scan(&Settings::load(&fresh.dir)?)?;
    let mut differ = Vec::new();
    for name in tracked(&fresh)? {
        if let (Some(here), Some(there)) = (scan.files.get(&name), file(&fresh.dir.join(&name))?)
            && *here != there
        {
            differ.push(name);
        }
    }
    let side = match side {
        Some(side) => side,
        None if differ.is_empty() => Side::Computer,
        None => {
            eprintln!("magic config: these differ between the repository and this computer:");
            for name in &differ {
                eprintln!("  {}", places.shown(name));
            }
            eprintln!(
                "Say which ones to take:\n  \
                 --use repo       the repository's; yours are copied to a backup folder\n  \
                 --use computer   this computer's; the repository keeps the old ones in its history"
            );
            std::process::exit(2);
        }
    };
    if fresh.head()?.is_none() {
        let name = github(&url).unwrap_or(url);
        std::fs::write(
            fresh.dir.join("README.md"),
            README.replace("OWNER/NAME", &name),
        )?;
        Settings::default().save(&fresh.dir)?;
    }
    std::fs::rename(&fresh.dir, &dir)?;
    let repo = Repo { dir };
    // Files that only the repository has would count as deleted here.
    let first = apply(&repo, &places, &Scan::default(), |name| {
        side == Side::Repo || !differ.iter().any(|d| d == name)
    })?;
    reload(&first.written);
    for name in &first.written {
        println!("updated  {}", places.shown(name));
    }
    if let Some(dir) = &first.saved {
        println!("what was replaced here is in {}", dir.display());
    }
    finish(sync(&repo, &places, None, false)?)?;
    if no_watch {
        return Ok(());
    }
    if let Err(e) = common::install_watch("config", TARGET) {
        eprintln!("magic config: it does not sync by itself yet: {e:#}");
    }
    Ok(())
}

// --- watch ---

/// Waits for a change here, or until it is time to ask for those of others.
fn wait(places: &Places, repo: &Repo) {
    let settings = Settings::load(&repo.dir).unwrap_or_default();
    let roots: Vec<_> = places
        .roots(&settings)
        .iter()
        .filter_map(|r| places.to_home(r))
        .filter(|p| p.exists())
        .collect();
    let pause = |s| std::thread::sleep(Duration::from_secs(s));
    if roots.is_empty() || !have("inotifywait") {
        return pause(FETCH_EVERY / 2);
    }
    let code = Command::new("inotifywait")
        .args([
            "--quiet",
            "--quiet",
            "--recursive",
            "--exclude",
            r"/\.git(/|$)",
        ])
        .args(["--timeout", &FETCH_EVERY.to_string()])
        .args([
            "--event",
            "close_write,move,create,delete,move_self,delete_self,attrib",
        ])
        .arg("--")
        .args(roots)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .ok()
        .and_then(|s| s.code());
    match code {
        // An editor may write several files.
        Some(0) => pause(3),
        Some(2) => {}
        _ => pause(60),
    }
}

fn watch() -> Result<()> {
    let repo = open()?;
    let places = places();
    if !have("inotifywait") {
        eprintln!("magic config: syncs every few minutes only (install inotify-tools)");
    }
    let mut told = String::new();
    loop {
        let result = lock().and_then(|_lock| sync(&repo, &places, None, false));
        let trouble = match &result {
            Ok(Synced::Done(done)) => {
                for line in &done.brought {
                    eprintln!("{line}");
                }
                for path in done.sent.iter().chain(&done.written) {
                    eprintln!("synced {}", places.shown(path));
                }
                if let Some(why) = &done.offline {
                    eprintln!("not sent yet: {why}");
                }
                String::new()
            }
            Ok(Synced::Conflict(paths)) => format!(
                "{} changed here and on another computer. Run: magic config sync",
                names(paths)
            ),
            Err(e) => format!("{e:#}"),
        };
        if !trouble.is_empty() && trouble != told {
            eprintln!("magic config: {trouble}");
            common::notify("config", &trouble);
        }
        told = trouble;
        wait(&places, &repo);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_addresses() {
        for url in [
            "https://github.com/a/b",
            "https://github.com/a/b.git",
            "git@github.com:a/b.git",
        ] {
            assert_eq!(github(url).as_deref(), Some("a/b"), "{url}");
        }
        assert_eq!(github("https://example.com/a/b"), None);
        assert_eq!(github("a/b"), None);
    }

    #[test]
    fn commit_names() {
        let list = |n: usize| (0..n).map(|i| format!("config/x/{i}")).collect::<Vec<_>>();
        assert_eq!(names(&list(2)), "0, 1");
        assert_eq!(names(&list(5)), "0, 1, 2 and 2 more");
    }
}
