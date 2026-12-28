//! `magic drive` (`dr`): encrypted two-way folder sync over rclone bisync.
//! Plan: docs/plans/drive-3-plan.md (decisions: drive-2-eval.md). Exit codes: 0 ok, 1 error,
//! 2 usage / invalid config / refused, 3 ee key locked, 4 drive blocked, held or needs resync.
mod args;
pub(super) mod config;
mod key;
mod lease;
mod mirror;
mod plan;
mod rclone;
mod state;
mod status;
mod trash;
mod watch;

use std::fmt;
use std::fs;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use zeroize::Zeroizing;

use self::args::{Action, Format, USAGE};
use self::config::{Config, Drive};
use self::key::Key;
use self::lease::Lease;
use self::plan::{InitCase, ResyncMode, Side};
use self::rclone::{Out, Rclone};
use self::state::{State, Status};
use crate::cmd::common;
use crate::cmd::env::{EeError, Exit};

/// An error with its own exit code; `run_code` prints `drive: <msg>` (when not empty).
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

pub fn coded(code: i32, msg: impl Into<String>) -> Coded {
    Coded {
        code,
        msg: msg.into(),
    }
}

/// Entry for `main.rs`: exits the process with the code of the action.
pub fn run(args: Vec<String>) -> Result<()> {
    let code = run_code(&args);
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// Runs `args` and returns the exit code.
pub fn run_code(argv: &[String]) -> i32 {
    match dispatch(argv) {
        Ok(()) => 0,
        Err(c) => {
            if !c.msg.is_empty() {
                eprintln!("drive: {c}");
            }
            c.code
        }
    }
}

/// `$XDG_CONFIG_HOME/magic/drive.toml`, fallback `~/.config/magic/drive.toml`.
pub fn config_path() -> PathBuf {
    let base = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home().join(".config"),
    };
    base.join("magic").join("drive.toml")
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Reads the config; a missing file is an empty config, a bad one exit 2.
pub fn load_config() -> Result<Config, Coded> {
    let path = config_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(coded(1, format!("{}: {e}", path.display()))),
    };
    config::parse(&text, &home()).map_err(|m| coded(2, format!("{}: {m}", path.display())))
}

fn dispatch(argv: &[String]) -> Result<(), Coded> {
    let action = match args::parse(argv) {
        Ok(a) => a,
        Err(m) => {
            eprintln!("drive: {m}");
            eprint!("{USAGE}");
            return Err(coded(2, ""));
        }
    };
    if action == Action::Help {
        print!("{USAGE}");
        return Ok(());
    }
    if action == Action::Config {
        return cmd_config();
    }
    let cfg = load_config()?;
    match action {
        Action::Help | Action::Config => Ok(()),
        a @ Action::Init { .. } => cmd_init(&cfg, a),
        a @ Action::Once { .. } => cmd_once(&cfg, a),
        a @ Action::Status { .. } => cmd_status(&cfg, a),
        a @ Action::Resync { .. } => cmd_resync(&cfg, a),
        a @ Action::KeyExport { .. } => cmd_key_export(&cfg, a),
        a @ Action::KeyImport { .. } => cmd_key_import(&cfg, a),
        a @ Action::Run { .. } => cmd_run(&cfg, a),
        a @ Action::Install { .. } => cmd_install(&cfg, a),
        a @ Action::Uninstall { .. } => cmd_uninstall(&cfg, a),
        a @ Action::Trash { .. } => cmd_trash(&cfg, a),
        a @ Action::Check { .. } => cmd_check(&cfg, a),
    }
}

fn cmd_config() -> Result<(), Coded> {
    println!("{}", config_path().display());
    Ok(())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home().join(fallback),
    }
}

/// `$XDG_STATE_HOME/magic`.
fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join("magic")
}

/// `$XDG_DATA_HOME/magic`.
fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("magic")
}

fn state_file(name: &str) -> PathBuf {
    state_dir().join("drive").join(format!("{name}.json"))
}

fn drive_paths(name: &str) -> plan::Paths {
    plan::paths(&state_dir(), &data_dir(), name)
}

/// D7: config `host` → `--host` → kernel host name → `$HOSTNAME` → `hostname`.
fn host_name(cfg: &Config, flag: Option<&str>) -> String {
    let nonempty = |s: String| {
        let t = s.trim().to_string();
        (!t.is_empty()).then_some(t)
    };
    let raw = cfg
        .host
        .clone()
        .and_then(nonempty)
        .or_else(|| flag.map(String::from).and_then(nonempty))
        .or_else(|| {
            fs::read_to_string("/proc/sys/kernel/hostname")
                .ok()
                .and_then(nonempty)
        })
        .or_else(|| std::env::var("HOSTNAME").ok().and_then(nonempty))
        .or_else(|| {
            std::process::Command::new("hostname")
                .output()
                .ok()
                .and_then(|o| nonempty(String::from_utf8_lossy(&o.stdout).into_owned()))
        })
        .unwrap_or_default();
    plan::host_clean(&raw)
}

fn ee_coded(e: EeError) -> Coded {
    let code = match e.code {
        Exit::Locked => 3,
        Exit::Usage => 2,
        _ => 1,
    };
    coded(code, e.msg)
}

fn io1(e: anyhow::Error) -> Coded {
    coded(1, format!("{e:#}"))
}

/// rclone from PATH, version floor checked (exit 1 below 1.76.0).
fn rclone_checked() -> Result<Rclone, Coded> {
    let rc = Rclone::find().ok_or_else(|| coded(1, "rclone not found on PATH (need >= 1.76.0)"))?;
    let out = rc.version().map_err(io1)?;
    plan::version_ok(&out.stdout).map_err(|m| {
        if m.contains("1.76.0") {
            coded(1, m)
        } else {
            coded(1, format!("{m}; need rclone >= 1.76.0"))
        }
    })?;
    Ok(rc)
}

/// The key of `name` from ee (locked = exit 3).
fn load_key(name: &str) -> Result<Key, Coded> {
    key::load(name).map_err(ee_coded)
}

/// `rc` with the crypt env of `d` (obscured passwords); no env when `encrypt = false`.
fn keyed(rc: &Rclone, d: &Drive, key: Option<&Key>) -> Result<Rclone, Coded> {
    let env = match key {
        Some(k) if d.encrypt => {
            let p1 = Zeroizing::new(key::obscure(&rc.bin, k.password()).map_err(io1)?);
            let p2 = Zeroizing::new(key::obscure(&rc.bin, k.password2()).map_err(io1)?);
            let mut env = plan::crypt_env(d, &p1, &p2);
            env.extend(mirror::env(d, &p1, &p2));
            env
        }
        _ => {
            eprintln!(
                "drive {}: encrypt = false: the remote holds plain files",
                d.name
            );
            vec![]
        }
    };
    Ok(Rclone {
        bin: rc.bin.clone(),
        env,
    })
}

/// Runs an rclone sync command; its stdout goes to our stderr (stdout = data only).
fn run_sync(rc: &Rclone, args: &[String]) -> Result<Out, Coded> {
    let o = rc.run(args).map_err(io1)?;
    if !o.stdout.is_empty() {
        eprint!("{}", o.stdout);
    }
    Ok(o)
}

fn check_ok(o: &Out, what: &str) -> Result<(), Coded> {
    if o.ok() {
        Ok(())
    } else {
        Err(coded(1, format!("rclone {what} failed (exit {})", o.code)))
    }
}

/// y/N on a tty, else `--yes` required (exit 2).
fn confirm(question: &str, yes: bool) -> Result<(), Coded> {
    if yes {
        return Ok(());
    }
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        return Err(coded(2, format!("{question}: not a tty; pass --yes")));
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    if matches!(line.trim(), "y" | "Y" | "yes") {
        Ok(())
    } else {
        Err(coded(2, "aborted"))
    }
}

fn local_side(p: &Path) -> Side {
    match fs::read_dir(p) {
        Err(_) => Side::Missing,
        Ok(rd) => {
            if rd.flatten().any(|e| e.file_name() != plan::CHECK_FILE) {
                Side::NonEmpty
            } else {
                Side::Empty
            }
        }
    }
}

fn remote_side(o: &Result<Out>) -> Side {
    match o {
        Ok(o) if o.ok() => {
            let any = o.stdout.lines().any(|l| {
                let l = l.trim();
                !l.is_empty() && l != plan::CHECK_FILE
            });
            if any { Side::NonEmpty } else { Side::Empty }
        }
        _ => Side::Missing,
    }
}

/// Relative paths (`/`-separated, sorted) of the files below `root`; symlinks not followed.
fn local_files(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&e.path(), &rel, out),
                Ok(_) => out.push(rel),
                Err(_) => {}
            }
        }
    }
    let mut out = vec![];
    walk(root, "", &mut out);
    out.sort();
    out
}

fn write_text(path: &Path, text: &str) -> Result<(), Coded> {
    crate::cmd::teach::store::write_atomic(path, text.as_bytes(), None).map_err(io1)
}

fn save_state(name: &str, st: &State) -> Result<(), Coded> {
    state::save(&state_file(name), st).map_err(io1)
}

fn load_state(name: &str) -> Result<Option<State>, Coded> {
    state::load(&state_file(name)).map_err(io1)
}

fn resync_hint(name: &str) -> String {
    format!("hint: drive resync {name} --from local|remote|newer")
}

/// Exit for a classified run (0 ok, 4 held/blocked/needs resync, else 1).
fn status_result(name: &str, s: Status, exit: i32) -> Result<(), Coded> {
    match s {
        Status::Ok => Ok(()),
        Status::Held => Err(coded(
            4,
            format!(
                "{name}: held (too many deletes); hint: drive once {name} --dry-run, then drive once {name} --force"
            ),
        )),
        Status::Blocked | Status::NeedsResync => Err(coded(
            4,
            format!("{name}: {}; {}", s.as_str(), resync_hint(name)),
        )),
        Status::Error | Status::New => Err(coded(
            1,
            format!("{name}: rclone bisync failed (exit {exit})"),
        )),
    }
}

/// Removes stale `*.lst-err` listings after a successful resync.
fn clear_lst_err(workdir: &Path) {
    if let Ok(rd) = fs::read_dir(workdir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().ends_with(".lst-err") {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// Runs `body` while holding the remote lease (D4). `Ok(None)` = skipped (other host).
fn leased<T>(
    rc: &Rclone,
    cfg: &Config,
    d: &Drive,
    host: &str,
    body: impl FnOnce() -> Result<T, Coded>,
) -> Result<Option<T>, Coded> {
    let dir = plan::remote_path(d, "lease");
    let list = || -> Result<Vec<(String, u64)>, Coded> {
        let o = rc.lsf(&dir).map_err(io1)?;
        if o.ok() {
            Ok(lease::parse_names(&o.stdout))
        } else if o.code == 3 {
            // directory not found: no lease yet
            Ok(vec![])
        } else {
            eprint!("{}", o.stderr);
            Err(coded(
                1,
                format!("rclone lsf {dir} failed (exit {})", o.code),
            ))
        }
    };
    let t = now();
    if let Lease::Skip(h) = lease::decide(host, &list()?, t, cfg.lease_ttl, false) {
        eprintln!("drive {}: skipped: host {h} holds the lease", d.name);
        return Ok(None);
    }
    let mine = format!("{dir}/{}", lease::file_name(host, t));
    check_ok(&rc.touch(&mine).map_err(io1)?, "touch (lease)")?;
    let after = match list() {
        Ok(a) => a,
        Err(e) => {
            let _ = rc.delete(&mine);
            return Err(e);
        }
    };
    if lease::decide(host, &after, t, cfg.lease_ttl, true) == Lease::Release {
        let _ = rc.delete(&mine);
        eprintln!("drive {}: skipped: another host took the lease", d.name);
        return Ok(None);
    }
    let r = body();
    let _ = rc.delete(&mine);
    for s in lease::stale_own(host, &after, t, cfg.lease_ttl) {
        let _ = rc.delete(&format!("{dir}/{s}"));
    }
    r.map(Some)
}

fn cmd_init(cfg: &Config, a: Action) -> Result<(), Coded> {
    let Action::Init {
        name,
        local,
        remote,
        mirrors,
        merge,
        no_encrypt,
        yes,
        host,
    } = a
    else {
        return Err(coded(2, "init: bad action"));
    };
    let path = config_path();
    if cfg.drive(&name).is_some() {
        return Err(coded(
            2,
            format!(
                "drive {name} already exists in {}; never overwritten",
                path.display()
            ),
        ));
    }
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(coded(1, format!("{}: {e}", path.display()))),
    };
    let mut local = local;
    if !local.starts_with('~')
        && !Path::new(&local).is_absolute()
        && let Ok(cwd) = std::env::current_dir()
    {
        local = cwd.join(&local).to_string_lossy().into_owned();
    }
    let mut draft = Drive::new(&name, Path::new(&local), &remote);
    draft.mirrors = mirrors
        .into_iter()
        .map(|remote| config::Mirror {
            remote,
            encrypt: !no_encrypt,
        })
        .collect();
    draft.encrypt = !no_encrypt;
    let mut base = text.clone();
    match (&cfg.host, &host) {
        (None, Some(h)) => base = format!("host = \"{}\"\n{base}", plan::host_clean(h)),
        (Some(c), Some(h)) if plan::host_clean(c) != plan::host_clean(h) => {
            eprintln!("drive: config host {c:?} wins over --host {h:?}");
        }
        _ => {}
    }
    let new_text = config::append_drive(&base, &draft);
    let parsed = config::parse(&new_text, &home()).map_err(|m| coded(2, format!("init: {m}")))?;
    let d = parsed
        .drive(&name)
        .cloned()
        .ok_or_else(|| coded(2, "init: drive missing after parse"))?;
    let host = host_name(&parsed, None);

    let rc = rclone_checked()?;
    let (key, new_key) = if d.encrypt {
        match key::load(&name) {
            Ok(k) => (Some(k), false),
            Err(e) if e.code != Exit::Locked && e.msg.starts_with("no env file named") => {
                (Some(key::generate()), true)
            }
            Err(e) => return Err(ee_coded(e)),
        }
    } else {
        (None, false)
    };
    let rc = keyed(&rc, &d, key.as_ref())?;
    let data = plan::data_path(&d);
    let has_state = state_file(&name).exists();
    let case = plan::init_case(
        local_side(&d.local),
        remote_side(&rc.lsf(&data)),
        has_state,
        merge,
    );
    let mode = match case {
        InitCase::Refuse => {
            return Err(coded(
                2,
                format!(
                    "init {name}: both {} and {} hold files; pass --merge to merge them (newer wins, dry run first)",
                    d.local.display(),
                    d.remote
                ),
            ));
        }
        InitCase::Held => {
            return Err(coded(
                4,
                format!(
                    "init {name}: {} is empty but the remote is not and the drive has state (unmounted disk?); not pulling",
                    d.local.display()
                ),
            ));
        }
        InitCase::Push => ResyncMode::Path1,
        InitCase::Pull => ResyncMode::Path2,
        InitCase::Merge => ResyncMode::Newer,
    };
    let p = drive_paths(&name);
    fs::create_dir_all(&p.workdir)
        .map_err(|e| coded(1, format!("{}: {e}", p.workdir.display())))?;
    let filters = plan::filters_text(&d);
    write_text(&p.filters, &filters)?;
    let date = plan::date_from_epoch(now());
    let args = plan::resync_args(&d, &p, &host, &date, mode);
    if case == InitCase::Merge {
        eprintln!("drive {name}: merge dry run:");
        let mut dry = args.clone();
        dry.push("--dry-run".into());
        check_ok(&run_sync(&rc, &dry)?, "bisync --dry-run")?;
        confirm(
            &format!("merge {} with {}", d.local.display(), d.remote),
            yes,
        )?;
    }
    if new_key && let Some(k) = &key {
        key::store(&name, k).map_err(ee_coded)?;
        eprintln!(
            "drive {name}: new key stored in ee as drive-{name}; back it up with `drive key export {name}`"
        );
    }
    fs::create_dir_all(&d.local).map_err(|e| coded(1, format!("{}: {e}", d.local.display())))?;
    let check = d.local.join(plan::CHECK_FILE);
    if !check.exists() {
        fs::write(&check, "").map_err(|e| coded(1, format!("{}: {e}", check.display())))?;
    }
    check_ok(&rc.mkdir(&data).map_err(io1)?, "mkdir")?;
    check_ok(
        &rc.touch(&format!("{data}/{}", plan::CHECK_FILE))
            .map_err(io1)?,
        "touch",
    )?;
    let o = run_sync(&rc, &args)?;
    let mut st = State {
        last_run: now(),
        last_exit: o.code,
        filters_sha256: state::sha256_hex(&filters),
        ..State::default()
    };
    if !o.ok() {
        // No state: the config is not written, so a retry must start from scratch.
        return Err(coded(
            1,
            format!("init {name}: first sync failed (rclone exit {})", o.code),
        ));
    }
    st.status = Status::Ok;
    st.conflicts = status::conflicts(&local_files(&d.local), &host);
    write_text(&path, &new_text)?;
    save_state(&name, &st)?;
    eprintln!(
        "drive {name}: first sync done ({}); config {}",
        mode.as_str(),
        path.display()
    );
    Ok(())
}

/// The drives named in `names` (all when empty); unknown = exit 2.
fn pick<'a>(cfg: &'a Config, names: &[String]) -> Result<Vec<&'a Drive>, Coded> {
    if names.is_empty() {
        return Ok(cfg.drives.iter().collect());
    }
    names
        .iter()
        .map(|n| {
            cfg.drive(n).ok_or_else(|| {
                coded(
                    2,
                    format!("unknown drive {n} (see {})", config_path().display()),
                )
            })
        })
        .collect()
}

fn cmd_once(cfg: &Config, a: Action) -> Result<(), Coded> {
    let Action::Once {
        names,
        dry_run,
        force,
    } = a
    else {
        return Err(coded(2, "once: bad action"));
    };
    let drives = pick(cfg, &names)?;
    if drives.is_empty() {
        eprintln!("drive: no drives in {}", config_path().display());
        return Ok(());
    }
    let rc = rclone_checked()?;
    let host = host_name(cfg, None);
    let mut worst = 0;
    for d in drives {
        if let Err(c) = once_one(cfg, &rc, d, &host, dry_run, force) {
            if !c.msg.is_empty() {
                eprintln!("drive: {c}");
            }
            worst = worst.max(c.code);
        }
    }
    if worst == 0 {
        Ok(())
    } else {
        Err(coded(worst, ""))
    }
}

fn once_one(
    cfg: &Config,
    rc: &Rclone,
    d: &Drive,
    host: &str,
    dry_run: bool,
    force: bool,
) -> Result<(), Coded> {
    let name = &d.name;
    let mut st = match load_state(name)? {
        Some(s) if s.status != Status::New => s,
        _ => {
            return Err(coded(
                4,
                format!("{name}: no first sync yet; {}", resync_hint(name)),
            ));
        }
    };
    match st.status {
        Status::Blocked | Status::NeedsResync => {
            return status_result(name, st.status, st.last_exit);
        }
        Status::Held if !force && !dry_run => return status_result(name, st.status, st.last_exit),
        _ => {}
    }
    let filters = plan::filters_text(d);
    let sha = state::sha256_hex(&filters);
    if state::filters_changed(&st, &sha) {
        if !dry_run {
            st.status = Status::NeedsResync;
            save_state(name, &st)?;
        }
        return Err(coded(
            4,
            format!("{name}: the exclude list changed; {}", resync_hint(name)),
        ));
    }
    let p = drive_paths(name);
    fs::create_dir_all(&p.workdir)
        .map_err(|e| coded(1, format!("{}: {e}", p.workdir.display())))?;
    write_text(&p.filters, &filters)?;
    let key = if d.encrypt {
        Some(load_key(name)?)
    } else {
        None
    };
    let rc = keyed(rc, d, key.as_ref())?;
    let t = now();
    let args = plan::bisync_args(d, &p, host, &plan::date_from_epoch(t), dry_run, force);
    if dry_run {
        return check_ok(&run_sync(&rc, &args)?, "bisync --dry-run");
    }
    let Some(o) = leased(&rc, cfg, d, host, || run_sync(&rc, &args))? else {
        return Ok(());
    };
    let s = state::classify(o.code, &o.stderr, state::has_lst_err(&p.workdir));
    st.status = s;
    st.last_run = t;
    st.last_exit = o.code;
    st.filters_sha256 = sha;
    let found = status::conflicts(&local_files(&d.local), host);
    for c in status::new_conflicts(&st.conflicts, &found) {
        common::notify(&format!("drive {name}"), &format!("conflict copy: {c}"));
    }
    st.conflicts = found;
    let mut mirror_failed = false;
    if s == Status::Ok && !d.mirrors.is_empty() && mirror::due(st.last_mirror, t, d.mirror_interval)
    {
        if run_mirrors(&rc, d, &p, &plan::date_from_epoch(t)) {
            st.last_mirror = t;
        } else {
            mirror_failed = true;
            common::notify(&format!("drive {name}"), "a mirror failed");
        }
    }
    save_state(name, &st)?;
    status_result(name, s, o.code)?;
    if mirror_failed {
        return Err(coded(1, format!("{name}: a mirror failed (see above)")));
    }
    Ok(())
}

/// One `rclone sync` per mirror; every failure is a warning. True when all succeeded.
fn run_mirrors(rc: &Rclone, d: &Drive, p: &plan::Paths, date: &str) -> bool {
    let mut all = true;
    for n in 1..=d.mirrors.len() {
        let ok = matches!(run_sync(rc, &mirror::mirror_args(d, n, p, date)), Ok(o) if o.ok());
        if !ok {
            eprintln!(
                "drive {}: warning: mirror {n} ({}) failed",
                d.name,
                d.mirrors[n - 1].remote
            );
            all = false;
        }
    }
    all
}

fn cmd_status(cfg: &Config, a: Action) -> Result<(), Coded> {
    let Action::Status { name, format } = a else {
        return Err(coded(2, "status: bad action"));
    };
    let names: Vec<String> = name.into_iter().collect();
    let drives = pick(cfg, &names)?;
    let version = Rclone::find()
        .and_then(|rc| rc.version().ok())
        .map(|o| rclone::version_number(&o.stdout))
        .unwrap_or_default();
    let format = format.unwrap_or(if std::io::stdout().is_terminal() {
        Format::Pretty
    } else {
        Format::Jsonl
    });
    let width = drives.iter().map(|d| d.name.len()).max().unwrap_or(0);
    let mut out = std::io::stdout().lock();
    for d in drives {
        let st = match state::load(&state_file(&d.name)) {
            Ok(s) => s.unwrap_or_default(),
            Err(e) => {
                eprintln!("drive: {e:#}");
                State {
                    status: Status::Error,
                    ..State::default()
                }
            }
        };
        let row = status::Row {
            name: d.name.clone(),
            status: st.status,
            last_run: st.last_run,
            last_exit: st.last_exit,
            conflicts: st.conflicts.len(),
            key_exported: st.key_exported,
            rclone: version.clone(),
        };
        let r = match format {
            Format::Jsonl => writeln!(out, "{}", status::line_json(&row)),
            Format::Pretty => {
                let r = writeln!(out, "{}", status::line_tty(&row, width));
                match status::hint(&row) {
                    Some(h) => writeln!(out, "{:w$}  {h}", "", w = width),
                    None => r,
                }
            }
        };
        if r.is_err() {
            break;
        }
    }
    Ok(())
}

fn cmd_resync(cfg: &Config, a: Action) -> Result<(), Coded> {
    let Action::Resync { name, from, yes } = a else {
        return Err(coded(2, "resync: bad action"));
    };
    let d = pick(cfg, std::slice::from_ref(&name))?[0];
    let mode = match from {
        args::From::Local => ResyncMode::Path1,
        args::From::Remote => ResyncMode::Path2,
        args::From::Newer => ResyncMode::Newer,
    };
    let rc = rclone_checked()?;
    let host = host_name(cfg, None);
    let mut st = load_state(&name)?.unwrap_or_default();
    let filters = plan::filters_text(d);
    let p = drive_paths(&name);
    fs::create_dir_all(&p.workdir)
        .map_err(|e| coded(1, format!("{}: {e}", p.workdir.display())))?;
    write_text(&p.filters, &filters)?;
    let key = if d.encrypt {
        Some(load_key(&name)?)
    } else {
        None
    };
    let rc = keyed(&rc, d, key.as_ref())?;
    let t = now();
    let args = plan::resync_args(d, &p, &host, &plan::date_from_epoch(t), mode);
    eprintln!(
        "drive {name}: resync dry run (--resync-mode {}):",
        mode.as_str()
    );
    let mut dry = args.clone();
    dry.push("--dry-run".into());
    check_ok(&run_sync(&rc, &dry)?, "bisync --resync --dry-run")?;
    confirm(&format!("resync {name} ({})", mode.as_str()), yes)?;
    let Some(o) = leased(&rc, cfg, d, &host, || run_sync(&rc, &args))? else {
        return Ok(());
    };
    st.last_run = t;
    st.last_exit = o.code;
    if o.ok() {
        clear_lst_err(&p.workdir);
        st.status = Status::Ok;
        st.filters_sha256 = state::sha256_hex(&filters);
        st.conflicts = status::conflicts(&local_files(&d.local), &host);
    } else {
        st.status = match state::classify(o.code, &o.stderr, state::has_lst_err(&p.workdir)) {
            Status::Blocked => Status::NeedsResync,
            _ => Status::Error,
        };
    }
    save_state(&name, &st)?;
    if o.ok() {
        eprintln!("drive {name}: resync done");
        Ok(())
    } else {
        Err(coded(
            1,
            format!("{name}: resync failed (rclone exit {})", o.code),
        ))
    }
}

fn cmd_key_export(cfg: &Config, a: Action) -> Result<(), Coded> {
    let Action::KeyExport { name, yes } = a else {
        return Err(coded(2, "key export: bad action"));
    };
    let d = pick(cfg, std::slice::from_ref(&name))?[0];
    if !yes && !std::io::stdout().is_terminal() {
        return Err(coded(
            2,
            "key export: stdout is not a tty; pass --yes to write the key to a pipe or file",
        ));
    }
    let k = load_key(&name)?;
    let text = Zeroizing::new(key::export_section(&name, &d.remote, &k, d.name_encoding));
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|_| out.flush())
        .map_err(|e| coded(1, format!("stdout: {e}")))?;
    let mut st = load_state(&name)?.unwrap_or_default();
    st.key_exported = true;
    save_state(&name, &st)
}

fn cmd_key_import(_cfg: &Config, a: Action) -> Result<(), Coded> {
    let Action::KeyImport { name } = a else {
        return Err(coded(2, "key import: bad action"));
    };
    if !config::valid_name(&name) {
        return Err(coded(2, "key import: name must match [a-z0-9_]{1,32}"));
    }
    let mut buf = Zeroizing::new(Vec::new());
    std::io::stdin()
        .take(64 * 1024)
        .read_to_end(&mut buf)
        .map_err(|e| coded(1, format!("stdin: {e}")))?;
    let k = Key::parse(&buf).map_err(|m| coded(2, format!("key import: {m}")))?;
    key::store(&name, &k).map_err(|e| {
        if e.msg.ends_with("already exists") {
            coded(
                2,
                format!("key import: ee file drive-{name} already exists; never overwritten"),
            )
        } else {
            ee_coded(e)
        }
    })?;
    eprintln!("drive {name}: key stored in ee as drive-{name}");
    Ok(())
}

/// One drive's run loop (own thread): pass on start, on change (debounced), every interval.
fn watch_drive(cfg: Config, d: Drive, watcher: bool) {
    use self::watch::{Event, Step};
    let Some(rc) = Rclone::find() else {
        return;
    };
    let host = host_name(&cfg, None);
    let tool = format!("drive {}", d.name);
    let s = watch::Sched {
        debounce: cfg.debounce,
        min_gap: cfg.min_gap,
        interval: d.interval,
    };
    let (mut ev, mut watching, mut last_end) = (Event::Start, watcher, 0u64);
    let mut notified: Option<Status> = None;
    let mut pruned_on = String::new();
    loop {
        let since = if last_end == 0 {
            u64::MAX
        } else {
            now().saturating_sub(last_end)
        };
        match watch::next(since, &s, ev) {
            Step::Backoff => {
                eprintln!("drive {}: inotifywait failed; interval-only", d.name);
                common::notify(&tool, "inotifywait failed; syncing every interval only");
                std::thread::sleep(std::time::Duration::from_secs(watch::BACKOFF));
                watching = false;
                ev = Event::Timeout;
                continue;
            }
            Step::Sync { wait } => std::thread::sleep(std::time::Duration::from_secs(wait)),
        }
        // Start the watcher before the pass: a change during the pass ends it at once.
        let mut child = if watching {
            std::process::Command::new("inotifywait")
                .args(watch::watch_args(&d.local, d.interval))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok()
        } else {
            None
        };
        if watching && child.is_none() {
            ev = Event::Failed;
            continue;
        }
        let r = once_one(&cfg, &rc, &d, &host, false, false);
        last_end = now();
        let today = plan::date_from_epoch(last_end);
        if today != pruned_on {
            pruned_on = today.clone();
            if let Err(c) = keyed_for(&rc, &d).and_then(|k| prune_drive(&k, &d, &today)) {
                eprintln!("drive: {}: prune: {c}", d.name);
            }
        }
        let mut blocked = false;
        if let Err(c) = r {
            if !c.msg.is_empty() {
                eprintln!("drive: {c}");
            }
            if c.code == 4 {
                blocked = true;
            } else {
                common::notify(&tool, &format!("error: {}", c.msg));
                std::thread::sleep(std::time::Duration::from_secs(watch::BACKOFF));
            }
        }
        let st = load_state(&d.name).ok().flatten().map(|s| s.status);
        match st {
            Some(x @ (Status::Held | Status::Blocked | Status::NeedsResync))
                if notified != Some(x) =>
            {
                common::notify(&tool, &format!("{}; {}", x.as_str(), resync_hint(&d.name)));
                notified = Some(x);
            }
            Some(Status::Ok) => notified = None,
            _ => {}
        }
        ev = match child.as_mut() {
            Some(c) if !blocked => event_wait(c),
            other => {
                if let Some(c) = other {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                std::thread::sleep(std::time::Duration::from_secs(d.interval));
                Event::Timeout
            }
        };
    }
}

fn event_wait(c: &mut std::process::Child) -> watch::Event {
    watch::event_of(c.wait().ok().and_then(|s| s.code()))
}

fn cmd_run(cfg: &Config, a: Action) -> Result<(), Coded> {
    let Action::Run { names } = a else {
        return Err(coded(2, "run: bad action"));
    };
    let drives = pick(cfg, &names)?;
    if drives.is_empty() {
        return Err(coded(
            2,
            format!("no drives in {}", config_path().display()),
        ));
    }
    rclone_checked()?;
    let watcher = common::have("inotifywait");
    if !watcher {
        eprintln!(
            "drive: inotifywait not found; syncing every interval only (install inotify-tools)"
        );
    }
    let handles: Vec<_> = drives
        .into_iter()
        .map(|d| {
            let (c, d) = (cfg.clone(), d.clone());
            std::thread::spawn(move || watch_drive(c, d, watcher))
        })
        .collect();
    for h in handles {
        let _ = h.join();
    }
    Ok(())
}

fn cmd_install(cfg: &Config, a: Action) -> Result<(), Coded> {
    let Action::Install { names, force } = a else {
        return Err(coded(2, "install: bad action"));
    };
    let drives = pick(cfg, &names)?;
    if !common::have("systemctl") {
        return Err(coded(
            1,
            "systemctl not found: systemd user units are unavailable here",
        ));
    }
    let user = std::env::var("USER").unwrap_or_default();
    let linger = std::process::Command::new("loginctl")
        .args(["show-user", &user, "-p", "Linger"])
        .output()
        .map(|o| common::linger_enabled(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or(false);
    if !linger {
        eprintln!(
            "warning: lingering is off, so drives stop when you log out. Enable: sudo loginctl enable-linger {user}"
        );
    }
    let exe = std::env::current_exe().map_err(|e| coded(1, e.to_string()))?;
    let text = common::unit_text(&exe.to_string_lossy(), "drive");
    let path = common::unit_dir().join(common::unit_name("drive", ""));
    match fs::read_to_string(&path) {
        Ok(old) if old == text => {}
        Ok(_) if !force => {
            return Err(coded(
                2,
                format!(
                    "{} exists and differs; use --force to overwrite",
                    path.display()
                ),
            ));
        }
        _ => {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir).map_err(|e| coded(1, format!("{}: {e}", dir.display())))?;
            }
            fs::write(&path, &text).map_err(|e| coded(1, format!("{}: {e}", path.display())))?;
            eprintln!("wrote {}", path.display());
        }
    }
    common::systemctl(&["daemon-reload"]).map_err(io1)?;
    for d in drives {
        let u = common::unit_name("drive", &d.name);
        if !common::systemctl(&["enable", "--now", &u]).map_err(io1)? {
            return Err(coded(1, format!("systemctl enable --now {u} failed")));
        }
        eprintln!("enabled {u}; logs: journalctl --user -u {u} -f");
    }
    Ok(())
}

fn cmd_uninstall(cfg: &Config, a: Action) -> Result<(), Coded> {
    let Action::Uninstall { names } = a else {
        return Err(coded(2, "uninstall: bad action"));
    };
    for d in pick(cfg, &names)? {
        let u = common::unit_name("drive", &d.name);
        if common::systemctl(&["disable", "--now", &u]).map_err(io1)? {
            eprintln!("disabled {u}");
        }
    }
    Ok(())
}

/// The drive of `name` (unknown = exit 2).
fn one<'a>(cfg: &'a Config, name: &str) -> Result<&'a Drive, Coded> {
    Ok(pick(cfg, &[name.to_string()])?[0])
}

/// rclone with the drive's crypt env (key loaded from ee when encrypted).
fn keyed_for(rc: &Rclone, d: &Drive) -> Result<Rclone, Coded> {
    let key = if d.encrypt {
        Some(load_key(&d.name)?)
    } else {
        None
    };
    keyed(rc, d, key.as_ref())
}

/// Remote trash roots: the drive's remote, then each mirror.
fn trash_roots(d: &Drive) -> Vec<(String, String)> {
    let mut v = vec![("remote".to_string(), plan::remote_path(d, "trash"))];
    for n in 1..=d.mirrors.len() {
        v.push((format!("mirror{n}"), mirror::path(d, n, "trash")));
    }
    v
}

fn local_trash_dirs(root: &Path) -> Vec<String> {
    let names: Vec<String> = fs::read_dir(root)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let mut v = trash::parse_dirs(&names.join("\n"));
    v.sort();
    v
}

fn dir_bytes(p: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(p) else { return 0 };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_bytes(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Dated trash dirs under a remote path (`lsf` exit 3 = none).
fn remote_trash_dirs(rc: &Rclone, root: &str) -> Result<Vec<String>, Coded> {
    let o = rc
        .run_quiet(&["lsf".into(), "--dirs-only".into(), root.into()])
        .map_err(io1)?;
    match o.code {
        0 => Ok(trash::parse_dirs(&o.stdout)),
        3 => Ok(vec![]),
        c => Err(coded(1, format!("rclone lsf {root} failed (exit {c})"))),
    }
}

/// Removes trash dirs older than `trash_days`, local and remote (mirrors too). Returns the count.
fn prune_drive(rc: &Rclone, d: &Drive, today: &str) -> Result<usize, Coded> {
    let p = drive_paths(&d.name);
    let mut n = 0;
    for day in trash::expired(&local_trash_dirs(&p.trash_local_root), today, d.trash_days) {
        let dir = p.trash_local_root.join(&day);
        fs::remove_dir_all(&dir).map_err(|e| coded(1, format!("{}: {e}", dir.display())))?;
        eprintln!("drive {}: pruned local trash {day}", d.name);
        n += 1;
    }
    for (label, root) in trash_roots(d) {
        for day in trash::expired(&remote_trash_dirs(rc, &root)?, today, d.trash_days) {
            let o = rc
                .run_quiet(&["purge".into(), format!("{root}/{day}")])
                .map_err(io1)?;
            check_ok(&o, "purge")?;
            eprintln!("drive {}: pruned {label} trash {day}", d.name);
            n += 1;
        }
    }
    Ok(n)
}

fn cmd_trash(cfg: &Config, a: Action) -> Result<(), Coded> {
    let Action::Trash { name, prune } = a else {
        return Err(coded(2, "trash: bad action"));
    };
    let d = one(cfg, &name)?;
    let rc = keyed_for(&rclone_checked()?, d)?;
    if prune {
        let n = prune_drive(&rc, d, &plan::date_from_epoch(now()))?;
        eprintln!("drive {name}: {n} trash dir(s) pruned");
        return Ok(());
    }
    let p = drive_paths(&name);
    let mut o = std::io::stdout().lock();
    for day in local_trash_dirs(&p.trash_local_root) {
        let b = dir_bytes(&p.trash_local_root.join(&day));
        let _ = writeln!(o, "local\t{day}\t{b}");
    }
    for (label, root) in trash_roots(d) {
        for day in remote_trash_dirs(&rc, &root)? {
            let r = rc
                .run_quiet(&["size".into(), "--json".into(), format!("{root}/{day}")])
                .map_err(io1)?;
            check_ok(&r, "size")?;
            let b = trash::parse_size(&r.stdout).unwrap_or(0);
            let _ = writeln!(o, "{label}\t{day}\t{b}");
        }
    }
    Ok(())
}

fn cmd_check(cfg: &Config, a: Action) -> Result<(), Coded> {
    let Action::Check { name } = a else {
        return Err(coded(2, "check: bad action"));
    };
    let d = one(cfg, &name)?;
    let rc = keyed_for(&rclone_checked()?, d)?;
    let p = drive_paths(&name);
    write_text(&p.filters, &plan::filters_text(d))?;
    let o = run_sync(&rc, &plan::check_args(d, &p))?;
    if o.ok() {
        return Ok(());
    }
    Err(coded(
        1,
        match plan::diff_count(&o.stderr) {
            Some(n) => format!("{name}: {n} differences"),
            None => format!("{name}: rclone check failed (exit {})", o.code),
        },
    ))
}
