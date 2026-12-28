//! `magic backup` (`bk`): encrypted archive of dotfiles and keys with 7za.
//!
//! Paths are stored relative to `$HOME` (7za runs from `$HOME`), so a restore works for
//! another user or home. The password goes to 7za as `-p…` and is never printed.
//! Config: `$XDG_CONFIG_HOME/magic/backup.toml` (see `magic backup config --init`).

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Parser, Subcommand};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

const OVERVIEW: &str = "Config: $XDG_CONFIG_HOME/magic/backup.toml (default ~/.config/magic/backup.toml).\n\
Password: env var named by `password_env` (default ZIP_PASS); `encrypt = false` skips it.\n\
Needs 7za (or 7z/7zz); rclone only when `remote` is set. Check with `magic doctor`.";

#[derive(Parser)]
#[command(
    name = "magic backup",
    about = "Encrypted backup of dotfiles, keys and shell history (alias: bk)",
    after_help = OVERVIEW,
    args_conflicts_with_subcommands = true,
    disable_help_subcommand = true
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Sub>,
    #[command(flatten)]
    run: RunArgs,
}

#[derive(Args, Default)]
struct RunArgs {
    /// list what would be archived, create nothing
    #[arg(long)]
    dry_run: bool,
}

#[derive(Subcommand)]
enum Sub {
    /// create an archive, upload (if `remote`), move to local_dir (default)
    Run(RunArgs),
    /// extract an archive (path, name, or `latest`)
    Restore {
        archive: String,
        /// target directory (default: $HOME)
        #[arg(long)]
        to: Option<PathBuf>,
        /// only these paths (relative to $HOME, or ~/...)
        #[arg(long, num_args = 1..)]
        only: Vec<String>,
        /// overwrite existing files
        #[arg(long)]
        force: bool,
        /// show what would be extracted
        #[arg(long)]
        dry_run: bool,
    },
    /// list local and remote archives
    List,
    /// print the effective config
    Config {
        /// write a commented default config (never overwrites)
        #[arg(long)]
        init: bool,
    },
}

// ---------------------------------------------------------------- config

#[derive(Deserialize, Default, Debug)]
#[serde(deny_unknown_fields)]
struct Raw {
    paths: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
    password_env: Option<String>,
    encrypt: Option<bool>,
    local_dir: Option<String>,
    remote: Option<String>,
    keep: Option<usize>,
    staging_dir: Option<String>,
}

#[derive(Serialize, Debug, PartialEq, Clone)]
pub(super) struct Config {
    paths: Vec<String>,
    exclude: Vec<String>,
    password_env: String,
    encrypt: bool,
    local_dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keep: Option<usize>,
    staging_dir: String,
    /// `paths` came from the config file: missing ones warn instead of being skipped silently.
    #[serde(skip)]
    explicit: bool,
}

const DEFAULT_PATHS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".gitconfig",
    ".config/git",
    ".npmrc",
    ".bashrc",
    ".bash_profile",
    ".bash_history",
    ".zshrc",
    ".zprofile",
    ".zsh_history",
    ".config/fish/config.fish",
    ".config/fish/conf.d",
    ".config/fish/functions",
    ".local/share/fish/fish_history",
    ".config/starship.toml",
    ".config/atuin/config.toml",
    ".local/share/atuin/history.db",
    ".config/nvim",
    ".config/Code/User/settings.json",
    ".config/Code/User/keybindings.json",
    ".config/Code/User/snippets",
    ".config/magic",
];

impl Default for Config {
    fn default() -> Self {
        Config {
            paths: DEFAULT_PATHS.iter().map(|s| s.to_string()).collect(),
            exclude: vec![".jai".into()],
            password_env: "ZIP_PASS".into(),
            encrypt: true,
            local_dir: "~/Documents/backup".into(),
            remote: None,
            keep: None,
            staging_dir: "/tmp".into(),
            explicit: false,
        }
    }
}

fn merge(raw: Raw) -> Config {
    let d = Config::default();
    Config {
        explicit: raw.paths.is_some(),
        paths: raw.paths.unwrap_or(d.paths),
        exclude: raw.exclude.unwrap_or(d.exclude),
        password_env: raw.password_env.unwrap_or(d.password_env),
        encrypt: raw.encrypt.unwrap_or(d.encrypt),
        local_dir: raw.local_dir.unwrap_or(d.local_dir),
        remote: raw.remote.filter(|r| !r.trim().is_empty()),
        keep: raw.keep.filter(|k| *k > 0),
        staging_dir: raw.staging_dir.unwrap_or(d.staging_dir),
    }
}

pub(super) fn parse_config(text: &str) -> Result<Config> {
    Ok(merge(toml::from_str::<Raw>(text)?))
}

fn config_path(xdg: Option<&str>, home: &Path) -> PathBuf {
    match xdg {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home.join(".config"),
    }
    .join("magic/backup.toml")
}

fn load_config(path: &Path) -> Result<(Config, bool)> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok((
            parse_config(&t).with_context(|| path.display().to_string())?,
            true,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Config::default(), false)),
        Err(e) => Err(e).with_context(|| path.display().to_string()),
    }
}

const TEMPLATE: &str = r##"# magic backup config. Everything here is optional; shown values are the defaults.

# Files or directories, relative to $HOME (or "~/..."). Missing ones warn and are skipped.
# Setting `paths` replaces the built-in list entirely.
paths = [
  ".ssh",
  ".gnupg",
  ".gitconfig",
  ".config/git",
  ".npmrc",
  ".bashrc",
  ".bash_profile",
  ".bash_history",
  ".zshrc",
  ".zprofile",
  ".zsh_history",
  ".config/fish/config.fish",
  ".config/fish/conf.d",
  ".config/fish/functions",
  ".local/share/fish/fish_history",
  ".config/starship.toml",
  ".config/atuin/config.toml",
  ".local/share/atuin/history.db",
  ".config/nvim",
  ".config/Code/User/settings.json",
  ".config/Code/User/keybindings.json",
  ".config/Code/User/snippets",
  ".config/magic",
]

# 7za -xr! patterns (matched at any depth).
exclude = [".jai"]

# Env var holding the archive password. Unencrypted archives need `encrypt = false`.
password_env = "ZIP_PASS"
encrypt = true

# Finished archives are moved here.
local_dir = "~/Documents/backup"

# Where the archive is built before it is moved.
staging_dir = "/tmp"

# Also upload with `rclone copy` to this destination (needs rclone).
# remote = "gdrive:dev/backup/"

# Keep only the newest N local archives; older backup archives in local_dir are deleted.
# keep = 10
"##;

// ---------------------------------------------------------------- pure helpers

/// Expand `~`/`~/x` and make relative paths absolute under `home`.
fn expand_dir(home: &Path, s: &str) -> PathBuf {
    if s == "~" {
        home.to_path_buf()
    } else if let Some(r) = s.strip_prefix("~/") {
        home.join(r)
    } else {
        let p = PathBuf::from(s);
        if p.is_absolute() { p } else { home.join(p) }
    }
}

/// Normalize a configured path to a clean path relative to `home`.
fn rel_path(home: &Path, s: &str) -> Result<String> {
    let s = s.trim();
    let p = if let Some(r) = s.strip_prefix("~/") {
        PathBuf::from(r)
    } else if s == "~" {
        bail!("`~` (whole home) is not allowed as a path");
    } else {
        let p = PathBuf::from(s);
        if p.is_absolute() {
            p.strip_prefix(home)
                .map_err(|_| anyhow!("{s}: outside {} (use paths under $HOME)", home.display()))?
                .to_path_buf()
        } else {
            p
        }
    };
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(x) => out.push(x),
            Component::CurDir => {}
            _ => bail!("{s}: `..` is not allowed"),
        }
    }
    if out.as_os_str().is_empty() {
        bail!("empty path");
    }
    Ok(out.to_string_lossy().into_owned())
}

fn archive_name(stamp: &str) -> String {
    format!("{stamp}-backup.zip")
}

/// `yyyy-mm-ddThh:mm-backup.zip`
fn is_archive(name: &str) -> bool {
    let Some(ts) = name.strip_suffix("-backup.zip") else {
        return false;
    };
    let b = ts.as_bytes();
    b.len() == 16
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 => *c == b':',
            _ => c.is_ascii_digit(),
        })
}

/// Archive names, newest first (ISO stamps sort lexically).
fn sorted_archives(names: &[String]) -> Vec<String> {
    let mut v: Vec<String> = names.iter().filter(|n| is_archive(n)).cloned().collect();
    v.sort_by(|a, b| b.cmp(a));
    v
}

fn latest(names: &[String]) -> Option<String> {
    sorted_archives(names).into_iter().next()
}

/// Names to delete so only the newest `keep` remain.
fn prune(names: &[String], keep: usize) -> Vec<String> {
    sorted_archives(names).into_iter().skip(keep).collect()
}

fn password_arg(pass: Option<&str>) -> Option<String> {
    pass.map(|p| format!("-p{p}"))
}

fn create_args(cfg: &Config, target: &str, pass: Option<&str>, paths: &[String]) -> Vec<String> {
    let mut a: Vec<String> = ["a", "-tzip", "-bd", "-snl"].map(String::from).into();
    for x in &cfg.exclude {
        a.push(format!("-xr!{x}"));
    }
    if let Some(p) = password_arg(pass) {
        a.push("-mem=AES256".into());
        a.push(p);
    }
    a.push(target.into());
    a.extend(paths.iter().cloned());
    a
}

fn extract_args(
    archive: &str,
    to: &Path,
    pass: Option<&str>,
    only: &[String],
    force: bool,
) -> Vec<String> {
    let mut a: Vec<String> = ["x", "-bd", if force { "-aoa" } else { "-aos" }]
        .map(String::from)
        .into();
    a.push(format!("-o{}", to.display()));
    if let Some(p) = password_arg(pass) {
        a.push(p);
    }
    a.push(archive.into());
    a.extend(only.iter().cloned());
    a
}

/// Hide `-p<secret>` for logging.
fn redact(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.starts_with("-p") {
                "-p***"
            } else {
                a.as_str()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Entry paths from `7za l -slt` output.
fn parse_slt(out: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut in_entries = false;
    let mut path: Option<String> = None;
    let mut dir = false;
    let flush = |p: &mut Option<String>, d: &mut bool, v: &mut Vec<String>| {
        if let Some(p) = p.take()
            && !*d
        {
            v.push(p);
        }
        *d = false;
    };
    for line in out.lines() {
        if line.starts_with("----------") {
            in_entries = true;
            continue;
        }
        if !in_entries {
            continue;
        }
        if line.is_empty() {
            flush(&mut path, &mut dir, &mut v);
        } else if let Some(p) = line.strip_prefix("Path = ") {
            flush(&mut path, &mut dir, &mut v);
            path = Some(p.to_string());
        } else if line == "Folder = +" {
            dir = true;
        }
    }
    flush(&mut path, &mut dir, &mut v);
    v
}

fn matches_only(entry: &str, only: &[String]) -> bool {
    only.is_empty()
        || only.iter().any(|o| {
            entry == o
                || entry
                    .strip_prefix(o.as_str())
                    .is_some_and(|r| r.starts_with('/'))
        })
}

fn selected(entries: &[String], only: &[String]) -> Vec<String> {
    entries
        .iter()
        .filter(|e| matches_only(e, only))
        .cloned()
        .collect()
}

/// Selected entries that already exist under `dest`.
fn conflicts(entries: &[String], only: &[String], dest: &Path) -> Vec<String> {
    selected(entries, only)
        .into_iter()
        .filter(|e| std::fs::symlink_metadata(dest.join(e)).is_ok())
        .collect()
}

// ---------------------------------------------------------------- tools

fn find_bin(names: &[&str]) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for n in names {
        for d in std::env::split_paths(&path) {
            let p = d.join(n);
            if p.is_file() {
                return Some(n.to_string());
            }
        }
    }
    None
}

fn sevenzip() -> Result<String> {
    find_bin(&["7za", "7zz", "7z"]).ok_or_else(|| {
        anyhow!("7za not found: install p7zip (dnf install p7zip p7zip-plugins | apt install p7zip-full)")
    })
}

fn need_rclone() -> Result<()> {
    find_bin(&["rclone"])
        .map(|_| ())
        .ok_or_else(|| anyhow!("rclone not found (needed because `remote` is set): install rclone"))
}

/// Run 7z in `cwd`; exit 1 = warnings (ok), >1 = failure.
fn run_7z(bin: &str, args: &[String], cwd: &Path) -> Result<String> {
    let out = Command::new(bin)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::inherit())
        .output()
        .with_context(|| format!("run {bin} {}", redact(args)))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr);
    match out.status.code() {
        Some(0) => Ok(stdout),
        Some(1) => {
            eprintln!("backup: {bin} warnings:\n{}", stderr.trim());
            Ok(stdout)
        }
        c => bail!(
            "{bin} failed (exit {c:?}): {} {}\n{}{}",
            bin,
            redact(args),
            stderr.trim(),
            stdout
                .lines()
                .rev()
                .take(5)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n")
        ),
    }
}

fn rclone(args: &[&str]) -> Result<String> {
    let out = Command::new("rclone")
        .args(args)
        .output()
        .context("run rclone")?;
    if !out.status.success() {
        bail!(
            "rclone {} failed: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn stamp() -> Result<String> {
    let out = Command::new("date")
        .arg("+%Y-%m-%dT%H:%M")
        .output()
        .context("run date")?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn password(cfg: &Config, get: impl Fn(&str) -> Option<String>) -> Result<Option<String>> {
    if !cfg.encrypt {
        return Ok(None);
    }
    match get(&cfg.password_env).filter(|p| !p.is_empty()) {
        Some(p) => Ok(Some(p)),
        None => bail!(
            "${} is not set: export it, or set `encrypt = false` in the config for an unencrypted archive",
            cfg.password_env
        ),
    }
}

fn local_archives(dir: &Path) -> Vec<String> {
    let names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    sorted_archives(&names)
}

fn remote_archives(remote: &str) -> Result<Vec<String>> {
    need_rclone()?;
    let out = rclone(&["lsf", "--files-only", remote])?;
    let names: Vec<String> = out.lines().map(|l| l.trim().to_string()).collect();
    Ok(sorted_archives(&names))
}

fn move_file(from: &Path, to: &Path) -> Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to).with_context(|| format!("copy to {}", to.display()))?;
    std::fs::remove_file(from)?;
    Ok(())
}

// ---------------------------------------------------------------- commands

struct Env {
    home: PathBuf,
    cfg: Config,
    cfg_path: PathBuf,
    from_file: bool,
}

fn load_env() -> Result<Env> {
    let home = crate::tui::util::home()?;
    let xdg = std::env::var("XDG_CONFIG_HOME").ok();
    let cfg_path = config_path(xdg.as_deref(), &home);
    let (cfg, from_file) = load_config(&cfg_path)?;
    Ok(Env {
        home,
        cfg,
        cfg_path,
        from_file,
    })
}

/// (existing, missing) normalized relative paths.
fn plan(home: &Path, cfg: &Config) -> Result<(Vec<String>, Vec<String>)> {
    let (mut have, mut miss) = (Vec::new(), Vec::new());
    for p in &cfg.paths {
        let r = rel_path(home, p)?;
        if std::fs::symlink_metadata(home.join(&r)).is_ok() {
            if !have.contains(&r) {
                have.push(r);
            }
        } else {
            miss.push(r);
        }
    }
    Ok((have, miss))
}

fn do_run(e: &Env, dry: bool) -> Result<()> {
    let cfg = &e.cfg;
    let (have, miss) = plan(&e.home, cfg)?;
    if cfg.explicit {
        for m in &miss {
            eprintln!("backup: warning: ~/{m} not found, skipped");
        }
    }
    if have.is_empty() {
        bail!("nothing to back up: none of the configured paths exist");
    }
    let pass = password(cfg, |k| std::env::var(k).ok())?;
    let name = archive_name(&stamp()?);
    let staging = expand_dir(&e.home, &cfg.staging_dir);
    let target = staging.join(&name);
    let local = expand_dir(&e.home, &cfg.local_dir);
    let args = create_args(cfg, &target.to_string_lossy(), pass.as_deref(), &have);
    if dry {
        println!(
            "would archive ({} items, relative to {}):",
            have.len(),
            e.home.display()
        );
        for h in &have {
            let kind = if e.home.join(h).is_dir() { "/" } else { "" };
            println!("  {h}{kind}");
        }
        println!("command: 7za {}", redact(&args));
        println!(
            "then:{}\n  move to {}",
            cfg.remote
                .as_deref()
                .map(|r| format!("\n  rclone copy -> {r}"))
                .unwrap_or_default(),
            local.join(&name).display()
        );
        if let Some(k) = cfg.keep {
            println!("  keep newest {k} local archives");
        }
        return Ok(());
    }
    let bin = sevenzip()?;
    if cfg.remote.is_some() {
        need_rclone()?;
    }
    std::fs::create_dir_all(&staging)?;
    let _ = std::fs::remove_file(&target);
    eprintln!(
        "backup: archiving {} items -> {}",
        have.len(),
        target.display()
    );
    if let Err(err) = run_7z(&bin, &args, &e.home) {
        let _ = std::fs::remove_file(&target);
        return Err(err);
    }
    if let Some(r) = &cfg.remote {
        eprintln!("backup: uploading to {r}");
        rclone(&["copy", &target.to_string_lossy(), r])?;
    }
    std::fs::create_dir_all(&local)?;
    let dest = local.join(&name);
    move_file(&target, &dest)?;
    eprintln!("backup: saved {}", dest.display());
    if let Some(k) = cfg.keep {
        let names = local_archives(&local);
        for old in prune(&names, k) {
            std::fs::remove_file(local.join(&old))?;
            eprintln!("backup: pruned {old}");
        }
    }
    println!("{}", dest.display());
    Ok(())
}

fn do_list(e: &Env) -> Result<()> {
    let local = expand_dir(&e.home, &e.cfg.local_dir);
    println!("local ({}):", local.display());
    let names = local_archives(&local);
    if names.is_empty() {
        println!("  (none)");
    }
    for n in &names {
        let size = std::fs::metadata(local.join(n))
            .map(|m| m.len())
            .unwrap_or(0);
        println!("  {n}  {} KiB", size.div_ceil(1024));
    }
    if let Some(r) = &e.cfg.remote {
        println!("remote ({r}):");
        let names = remote_archives(r)?;
        if names.is_empty() {
            println!("  (none)");
        }
        for n in names {
            println!("  {n}");
        }
    }
    Ok(())
}

fn resolve_archive(e: &Env, arg: &str) -> Result<PathBuf> {
    let local = expand_dir(&e.home, &e.cfg.local_dir);
    if arg == "latest" {
        if let Some(n) = latest(&local_archives(&local)) {
            return Ok(local.join(n));
        }
        let Some(r) = &e.cfg.remote else {
            bail!(
                "no archives in {} and no `remote` configured",
                local.display()
            );
        };
        let Some(n) = latest(&remote_archives(r)?) else {
            bail!("no archives in {} or {r}", local.display());
        };
        let staging = expand_dir(&e.home, &e.cfg.staging_dir);
        std::fs::create_dir_all(&staging)?;
        let dst = staging.join(&n);
        eprintln!("backup: fetching {n} from {r}");
        rclone(&[
            "copyto",
            &format!("{}/{n}", r.trim_end_matches('/')),
            &dst.to_string_lossy(),
        ])?;
        return Ok(dst);
    }
    let direct = PathBuf::from(arg);
    if direct.is_file() {
        return Ok(direct);
    }
    let in_local = local.join(arg);
    if in_local.is_file() {
        return Ok(in_local);
    }
    bail!(
        "archive not found: {arg} (also tried {})",
        in_local.display()
    )
}

fn do_restore(
    e: &Env,
    archive: &str,
    to: Option<PathBuf>,
    only: &[String],
    force: bool,
    dry: bool,
) -> Result<()> {
    let bin = sevenzip()?;
    let arc = resolve_archive(e, archive)?;
    let to = to.unwrap_or_else(|| e.home.clone());
    let only: Vec<String> = only
        .iter()
        .map(|o| rel_path(&e.home, o))
        .collect::<Result<_>>()?;
    let pass = if e.cfg.encrypt {
        std::env::var(&e.cfg.password_env)
            .ok()
            .filter(|p| !p.is_empty())
    } else {
        None
    };
    let arc_s = arc.to_string_lossy().into_owned();
    let mut largs: Vec<String> = ["l", "-slt", "-bd"].map(String::from).into();
    if let Some(p) = password_arg(pass.as_deref()) {
        largs.push(p);
    }
    largs.push(arc_s.clone());
    let entries = parse_slt(&run_7z(&bin, &largs, Path::new("."))?);
    let sel = selected(&entries, &only);
    if sel.is_empty() {
        bail!("no matching entries in {}", arc.display());
    }
    let clash = conflicts(&entries, &only, &to);
    if !force && !clash.is_empty() {
        let mut m = format!(
            "{} existing file(s) under {} would be overwritten (use --force):",
            clash.len(),
            to.display()
        );
        for c in clash.iter().take(20) {
            m.push_str(&format!("\n  {c}"));
        }
        if clash.len() > 20 {
            m.push_str(&format!("\n  ... {} more", clash.len() - 20));
        }
        bail!(m);
    }
    if dry {
        println!(
            "would extract {} file(s) from {} to {}:",
            sel.len(),
            arc.display(),
            to.display()
        );
        for s in &sel {
            let tag = if clash.contains(s) {
                " (overwrite)"
            } else {
                ""
            };
            println!("  {s}{tag}");
        }
        return Ok(());
    }
    std::fs::create_dir_all(&to)?;
    run_7z(
        &bin,
        &extract_args(&arc_s, &to, pass.as_deref(), &only, force),
        Path::new("."),
    )?;
    eprintln!("backup: restored {} file(s) to {}", sel.len(), to.display());
    Ok(())
}

fn do_config(e: &Env, init: bool) -> Result<()> {
    if init {
        if e.cfg_path.exists() {
            bail!("{} exists, not overwriting", e.cfg_path.display());
        }
        if let Some(d) = e.cfg_path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&e.cfg_path, TEMPLATE)?;
        eprintln!("backup: wrote {}", e.cfg_path.display());
        return Ok(());
    }
    let src = if e.from_file {
        e.cfg_path.display().to_string()
    } else {
        format!(
            "built-in defaults ({} not found; `config --init` writes it)",
            e.cfg_path.display()
        )
    };
    println!("# {src}");
    print!("{}", toml::to_string_pretty(&e.cfg)?);
    Ok(())
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = Cli::try_parse_from(std::iter::once("backup".to_string()).chain(args));
    let cli = match cli {
        Ok(c) => c,
        Err(err) => {
            use clap::error::ErrorKind::{DisplayHelp, DisplayVersion};
            let ok = matches!(err.kind(), DisplayHelp | DisplayVersion);
            err.print()?;
            if ok {
                return Ok(());
            }
            std::process::exit(2);
        }
    };
    let e = load_env()?;
    match cli.cmd {
        None => do_run(&e, cli.run.dry_run),
        Some(Sub::Run(r)) => do_run(&e, r.dry_run),
        Some(Sub::Restore {
            archive,
            to,
            only,
            force,
            dry_run,
        }) => do_restore(&e, &archive, to, &only, force, dry_run),
        Some(Sub::List) => do_list(&e),
        Some(Sub::Config { init }) => do_config(&e, init),
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn template_equals_defaults() {
        assert_eq!(
            parse_config(TEMPLATE).unwrap(),
            Config {
                explicit: true,
                ..Config::default()
            }
        );
    }

    #[test]
    fn merge_defaults_and_overrides() {
        let c = parse_config("").unwrap();
        assert_eq!(c, Config::default());
        assert!(!c.explicit);
        let c =
            parse_config("paths=['.a']\nkeep=3\nremote='r:x/'\nencrypt=false\npassword_env='P'")
                .unwrap();
        assert_eq!(c.paths, s(&[".a"]));
        assert!(c.explicit && !c.encrypt);
        assert_eq!(
            (c.keep, c.remote.as_deref(), c.password_env.as_str()),
            (Some(3), Some("r:x/"), "P")
        );
        assert_eq!(c.exclude, s(&[".jai"]));
        assert_eq!(parse_config("keep=0\nremote=' '").unwrap().keep, None);
        assert!(parse_config("bogus=1").is_err());
    }

    #[test]
    fn config_location() {
        let h = Path::new("/h");
        assert_eq!(
            config_path(Some("/x"), h),
            PathBuf::from("/x/magic/backup.toml")
        );
        assert_eq!(
            config_path(Some(""), h),
            PathBuf::from("/h/.config/magic/backup.toml")
        );
        assert_eq!(
            config_path(None, h),
            PathBuf::from("/h/.config/magic/backup.toml")
        );
    }

    #[test]
    fn paths() {
        let h = Path::new("/home/u");
        assert_eq!(rel_path(h, ".ssh").unwrap(), ".ssh");
        assert_eq!(rel_path(h, "~/.config/./x").unwrap(), ".config/x");
        assert_eq!(rel_path(h, "/home/u/.npmrc").unwrap(), ".npmrc");
        assert!(rel_path(h, "/etc/passwd").is_err());
        assert!(rel_path(h, "../x").is_err());
        assert!(rel_path(h, "~").is_err());
        assert_eq!(
            expand_dir(h, "~/Documents/b"),
            PathBuf::from("/home/u/Documents/b")
        );
        assert_eq!(expand_dir(h, "/tmp"), PathBuf::from("/tmp"));
        assert_eq!(expand_dir(h, "b"), PathBuf::from("/home/u/b"));
    }

    #[test]
    fn naming_latest_prune() {
        assert_eq!(
            archive_name("2026-01-02T03:04"),
            "2026-01-02T03:04-backup.zip"
        );
        assert!(is_archive("2026-01-02T03:04-backup.zip"));
        assert!(!is_archive("2026-01-02-backup.zip"));
        assert!(!is_archive("notes.txt"));
        let n = s(&[
            "2026-01-02T03:04-backup.zip",
            "junk",
            "2026-03-01T00:00-backup.zip",
            "2025-12-31T23:59-backup.zip",
        ]);
        assert_eq!(latest(&n).as_deref(), Some("2026-03-01T00:00-backup.zip"));
        assert_eq!(prune(&n, 2), s(&["2025-12-31T23:59-backup.zip"]));
        assert!(prune(&n, 5).is_empty());
        assert_eq!(latest(&s(&["x"])), None);
    }

    #[test]
    fn args_and_redaction() {
        let cfg = Config::default();
        let a = create_args(&cfg, "/t/a.zip", Some("sec ret"), &s(&[".ssh", ".npmrc"]));
        assert!(a.contains(&"-psec ret".to_string()) && a.contains(&"-mem=AES256".into()));
        assert!(a.contains(&"-xr!.jai".to_string()));
        assert_eq!(&a[a.len() - 3..], &s(&["/t/a.zip", ".ssh", ".npmrc"])[..]);
        assert!(!redact(&a).contains("sec"));
        let a = create_args(&cfg, "/t/a.zip", None, &s(&[".a"]));
        assert!(
            !a.iter()
                .any(|x| x.starts_with("-p") || x.starts_with("-mem"))
        );
        let x = extract_args("/t/a.zip", Path::new("/o"), Some("p"), &s(&[".ssh"]), true);
        assert_eq!(x[..3], s(&["x", "-bd", "-aoa"])[..]);
        assert!(x.contains(&"-o/o".to_string()));
        assert_eq!(x.last().unwrap(), ".ssh");
        assert_eq!(
            extract_args("a", Path::new("/o"), None, &[], false)[2],
            "-aos"
        );
    }

    #[test]
    fn password_rules() {
        let mut c = Config::default();
        assert!(password(&c, |_| None).is_err());
        assert!(password(&c, |_| Some(String::new())).is_err());
        assert_eq!(
            password(&c, |k| (k == "ZIP_PASS").then(|| "x".into()))
                .unwrap()
                .as_deref(),
            Some("x")
        );
        c.encrypt = false;
        assert_eq!(password(&c, |_| Some("x".into())).unwrap(), None);
    }

    #[test]
    fn slt_and_selection() {
        let out = "7-Zip\n\nListing archive: a.zip\n\n--\nPath = a.zip\nType = zip\n\n----------\nPath = .ssh\nFolder = +\n\nPath = .ssh/id\nFolder = -\nSize = 3\n\nPath = .npmrc\nFolder = -\n\nPath = .sshx\nFolder = -\n";
        let e = parse_slt(out);
        assert_eq!(e, s(&[".ssh/id", ".npmrc", ".sshx"]));
        assert_eq!(selected(&e, &s(&[".ssh"])), s(&[".ssh/id"]));
        assert_eq!(selected(&e, &[]).len(), 3);
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".npmrc"), "").unwrap();
        assert_eq!(conflicts(&e, &[], d.path()), s(&[".npmrc"]));
        assert!(conflicts(&e, &s(&[".ssh"]), d.path()).is_empty());
    }

    #[test]
    fn plan_skips_missing() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a"), "").unwrap();
        let c = Config {
            paths: s(&["a", "~/b", "a"]),
            ..Config::default()
        };
        let (have, miss) = plan(d.path(), &c).unwrap();
        assert_eq!((have, miss), (s(&["a"]), s(&["b"])));
    }

    #[test]
    fn cli_parse() {
        assert!(Cli::try_parse_from(["b", "--dry-run"]).is_ok_and(|c| c.run.dry_run));
        assert!(
            Cli::try_parse_from([
                "b", "restore", "latest", "--only", ".ssh", ".npmrc", "--force"
            ])
            .is_ok()
        );
        assert!(Cli::try_parse_from(["b", "config", "--init"]).is_ok());
    }

    /// Real 7za round trip: run -> list -> restore (conflict, --only, --force).
    #[test]
    fn round_trip() {
        let Ok(bin) = sevenzip() else {
            eprintln!("skip: 7za missing");
            return;
        };
        let _ = bin;
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join(".jai")).unwrap();
        std::fs::write(home.join(".ssh/id"), "key").unwrap();
        std::fs::write(home.join(".jai/x"), "no").unwrap();
        std::fs::write(home.join(".npmrc"), "tok").unwrap();
        std::os::unix::fs::symlink(".npmrc", home.join("link")).unwrap();
        let cfg = Config {
            paths: s(&[".ssh", ".npmrc", ".jai", "missing", "link"]),
            local_dir: t.path().join("loc").to_string_lossy().into(),
            staging_dir: t.path().join("stage").to_string_lossy().into(),
            keep: Some(1),
            explicit: true,
            ..Config::default()
        };
        // unencrypted path is exercised via encrypt=false; encrypted via direct args below
        let e = Env {
            home: home.clone(),
            cfg: Config {
                encrypt: false,
                ..cfg.clone()
            },
            cfg_path: t.path().join("c.toml"),
            from_file: false,
        };
        do_run(&e, false).unwrap();
        let local = expand_dir(&home, &e.cfg.local_dir);
        let names = local_archives(&local);
        assert_eq!(names.len(), 1);
        let arc = local.join(&names[0]);
        let out = run_7z(
            "7za",
            &["l".into(), "-slt".into(), arc.to_string_lossy().into()],
            Path::new("."),
        )
        .unwrap();
        let ents = parse_slt(&out);
        assert!(
            ents.contains(&".ssh/id".to_string()) && ents.contains(&".npmrc".to_string()),
            "{ents:?}"
        );
        assert!(!ents.iter().any(|x| x.starts_with(".jai")), "{ents:?}");
        assert!(
            ents.iter()
                .all(|x| !x.starts_with('/') && !x.contains("home")),
            "{ents:?}"
        );

        let other = t.path().join("other");
        do_restore(&e, "latest", Some(other.clone()), &[], false, true).unwrap();
        assert!(!other.exists(), "dry run creates nothing");
        do_restore(
            &e,
            "latest",
            Some(other.clone()),
            &s(&[".ssh"]),
            false,
            false,
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(other.join(".ssh/id")).unwrap(),
            "key"
        );
        assert!(!other.join(".npmrc").exists());
        // existing file refused, then forced
        std::fs::write(other.join(".ssh/id"), "changed").unwrap();
        let err = do_restore(&e, "latest", Some(other.clone()), &[], false, false).unwrap_err();
        assert!(err.to_string().contains("--force"), "{err}");
        assert_eq!(
            std::fs::read_to_string(other.join(".ssh/id")).unwrap(),
            "changed"
        );
        do_restore(&e, &names[0], Some(other.clone()), &[], true, false).unwrap();
        assert_eq!(
            std::fs::read_to_string(other.join(".ssh/id")).unwrap(),
            "key"
        );
        assert_eq!(
            std::fs::read_to_string(other.join(".npmrc")).unwrap(),
            "tok"
        );

        // encrypted archive: wrong/no password must not yield plaintext
        let enc = t.path().join("enc.zip");
        let args = create_args(&cfg, &enc.to_string_lossy(), Some("pw"), &s(&[".ssh"]));
        run_7z("7za", &args, &home).unwrap();
        let bad = t.path().join("bad");
        let good = t.path().join("good");
        let r = run_7z(
            "7za",
            &extract_args(&enc.to_string_lossy(), &bad, Some("nope"), &[], false),
            Path::new("."),
        );
        assert!(r.is_err() || !bad.join(".ssh/id").exists());
        run_7z(
            "7za",
            &extract_args(&enc.to_string_lossy(), &good, Some("pw"), &[], false),
            Path::new("."),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(good.join(".ssh/id")).unwrap(),
            "key"
        );
    }

    #[test]
    fn config_init_never_overwrites() {
        let t = tempfile::tempdir().unwrap();
        let e = Env {
            home: t.path().into(),
            cfg: Config::default(),
            cfg_path: t.path().join("x/magic/backup.toml"),
            from_file: false,
        };
        do_config(&e, true).unwrap();
        assert!(
            std::fs::read_to_string(&e.cfg_path)
                .unwrap()
                .contains("password_env")
        );
        assert!(do_config(&e, true).is_err());
    }
}
