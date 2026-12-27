//! ee new and ee edit with safe temp files.
//!
//! Plaintext exists only in a private `magic-ee.*` directory (runtime dir or
//! `/dev/shm`, mode 0700) and only while the editor runs; the directory is
//! overwritten with zeros and removed on every exit path, including SIGTERM
//! and SIGHUP. Content is bytes: binary files edit fine, the shell syntax
//! check runs only on UTF-8 text.

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nix::sys::signal::{SigSet, Signal, kill};
use nix::sys::wait::{WaitStatus, waitpid};
use nix::unistd::Pid;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::emit::{EeError, Exit};
use super::key::MasterKey;
use super::store::{self, FailPoint, Kind};
use super::unlock::{Prompt, TtyPrompt};
use super::{Ctx, crypt, err_io, interactive, keycmd, unlock};

// ---------------------------------------------------------------- temp base

/// Where private temp directories may live.
pub struct BaseEnv<'a> {
    pub runtime: Option<&'a Path>,
    pub shm: &'a Path,
    /// `$TMPDIR` (or `/tmp`): used on macOS and with `MAGIC_EE_DISK_TMP=1`.
    pub tmpdir: PathBuf,
    pub allow_disk: bool,
    pub macos: bool,
    pub uid: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct NeedDiskTmp;

fn private_dir(dir: &Path, uid: u32) -> bool {
    fs::metadata(dir)
        .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.permissions().mode() & 0o777 == 0o700)
}

/// The directory for the temp dir and whether it is on disk (warn).
pub fn temp_base(e: &BaseEnv) -> Result<(PathBuf, bool), NeedDiskTmp> {
    if e.macos {
        return Ok((e.tmpdir.clone(), true));
    }
    if let Some(r) = e.runtime
        && private_dir(r, e.uid)
    {
        return Ok((r.to_path_buf(), false));
    }
    if e.shm.is_dir() {
        return Ok((e.shm.to_path_buf(), false));
    }
    if e.allow_disk {
        return Ok((e.tmpdir.clone(), true));
    }
    Err(NeedDiskTmp)
}

fn base_from_env(store: &Path) -> Result<(PathBuf, bool), EeError> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let tmpdir = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    temp_base(&BaseEnv {
        runtime: runtime.as_deref(),
        shm: Path::new("/dev/shm"),
        tmpdir,
        allow_disk: super::switch("MAGIC_EE_DISK_TMP"),
        macos: cfg!(target_os = "macos"),
        uid: fs::metadata(store).map_or(u32::MAX, |m| m.uid()),
    })
    .map_err(|_| {
        EeError::new(
            Exit::Error,
            "no private memory-backed temp dir (no 0700 $XDG_RUNTIME_DIR, no /dev/shm); \
             set MAGIC_EE_DISK_TMP=1 to allow $TMPDIR",
        )
    })
}

// ------------------------------------------------------------------- editor

/// `VISUAL` > `EDITOR` > `vi` (empty values count as unset).
pub fn editor_choice(visual: Option<&str>, editor: Option<&str>) -> String {
    [visual, editor]
        .into_iter()
        .flatten()
        .find(|s| !s.trim().is_empty())
        .unwrap_or("vi")
        .to_string()
}

fn first_word(cmd: &str) -> &str {
    let w = cmd.split_whitespace().next().unwrap_or("vi");
    Path::new(w)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(w)
}

/// argv that starts the editor on `path`; vim and nvim lose swap, backup,
/// undo and viminfo files.
pub fn editor_argv(cmd: &str, path: &Path) -> Vec<String> {
    let base = first_word(cmd).to_string();
    let p = path.to_string_lossy().into_owned();
    match base.as_str() {
        "vim" | "nvim" => vec![
            "sh".into(),
            "-c".into(),
            format!("{cmd} -n -i NONE --cmd 'set nobackup nowritebackup noundofile' \"$@\""),
            base,
            p,
        ],
        _ if cmd.split_whitespace().count() <= 1 => vec![cmd.trim().to_string(), p],
        _ => vec!["sh".into(), "-c".into(), format!("{cmd} \"$@\""), base, p],
    }
}

/// GUI editors return at once unless told to wait.
pub fn gui_wait_check(cmd: &str) -> Result<(), String> {
    const GUI: &[&str] = &[
        "code",
        "code-insiders",
        "codium",
        "subl",
        "sublime_text",
        "zed",
        "gedit",
        "atom",
        "mate",
        "kate",
        "xed",
        "pluma",
    ];
    let base = first_word(cmd);
    let waits = cmd
        .split_whitespace()
        .skip(1)
        .any(|w| matches!(w, "--wait" | "-w" | "-W"));
    if GUI.contains(&base) && !waits {
        Err(format!(
            "editor `{base}` returns before you finish; use `{base} --wait` in $VISUAL"
        ))
    } else {
        Ok(())
    }
}

// -------------------------------------------------------------- temp guard

const PID_FILE: &str = ".pid";

/// Private directory holding the plaintext; wiped on drop.
pub struct TempGuard {
    dir: PathBuf,
    file: PathBuf,
}

impl TempGuard {
    pub fn create(base: &Path, name: &str) -> io::Result<TempGuard> {
        let dir = tempfile::Builder::new()
            .prefix("magic-ee.")
            .tempdir_in(base)?
            .keep();
        let g = TempGuard {
            file: dir.join(name),
            dir,
        };
        fs::set_permissions(&g.dir, fs::Permissions::from_mode(0o700))?;
        fs::write(g.dir.join(PID_FILE), std::process::id().to_string())?;
        Ok(g)
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    #[cfg(test)]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Creates the (0600) editing file with `content`.
    pub fn write(&self, content: &[u8]) -> io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.file)?;
        f.write_all(content)?;
        f.sync_all()
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        wipe_dir(&self.dir);
    }
}

/// Overwrites a file with zeros (same length), syncs and unlinks it. Never
/// follows a symlink: it is only unlinked.
pub(super) fn wipe_file(path: &Path) {
    if let Ok(mut f) = OpenOptions::new()
        .write(true)
        .custom_flags(nix::fcntl::OFlag::O_NOFOLLOW.bits())
        .open(path)
        && let Ok(m) = f.metadata()
        && m.is_file()
    {
        let zeros = [0u8; 8192];
        let mut left = m.len();
        while left > 0 {
            let n = left.min(zeros.len() as u64) as usize;
            if f.write_all(&zeros[..n]).is_err() {
                break;
            }
            left -= n as u64;
        }
        let _ = f.sync_all();
    }
    let _ = fs::remove_file(path);
}

/// The guard dir is flat: regular files are zeroed, symlinks unlinked
/// (never followed), anything else (subdirs, specials) is left alone.
fn wipe_dir(dir: &Path) {
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            match fs::symlink_metadata(&p) {
                Ok(m) if m.is_file() => wipe_file(&p),
                Ok(m) if m.file_type().is_symlink() => {
                    let _ = fs::remove_file(&p);
                }
                _ => {}
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

/// Only a real directory of ours with no group/other bits may be swept.
pub(super) fn sweepable(meta_uid: u32, euid: u32, mode: u32, is_dir: bool) -> bool {
    is_dir && meta_uid == euid && mode & 0o077 == 0
}

/// Removes `magic-ee.*` dirs in `base` whose owner process is gone.
pub fn wipe_stale(base: &Path) {
    for dir in stale_dirs(base) {
        wipe_dir(&dir);
    }
}

/// `magic-ee.*` dirs in `base` whose owner process is gone (read only).
pub fn stale_dirs(base: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let Ok(rd) = fs::read_dir(base) else {
        return out;
    };
    // our effective uid: the owner of a file we just made (no unsafe, no extra nix feature)
    let Some(euid) = tempfile::tempfile()
        .and_then(|f| f.metadata())
        .ok()
        .map(|m| m.uid())
    else {
        return out;
    };
    for e in rd.flatten() {
        if !e.file_name().to_string_lossy().starts_with("magic-ee.") {
            continue;
        }
        let dir = e.path();
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            continue;
        };
        if !sweepable(meta.uid(), euid, meta.mode(), meta.file_type().is_dir()) {
            continue;
        }
        let stale = match fs::read_to_string(dir.join(PID_FILE))
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            Some(pid) => {
                pid != std::process::id() as i32
                    && kill(Pid::from_raw(pid), None) == Err(nix::errno::Errno::ESRCH)
            }
            // no pid yet: only an old dir is abandoned
            None => meta
                .modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|a| a > Duration::from_secs(60)),
        };
        if stale {
            out.push(dir);
        }
    }
    out
}

/// Places a session may have used for its temp dir.
pub fn temp_bases() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    v.push(PathBuf::from("/dev/shm"));
    v
}

/// Stale-dir sweep over the places a session may have used.
pub fn wipe_stale_default() {
    for b in temp_bases() {
        wipe_stale(&b);
    }
}

// ------------------------------------------------------------ syntax check

/// `bash -n` over UTF-8 text on stdin; `Some(first error line)` on a finding.
pub fn syntax_check(text: &str) -> Option<String> {
    syntax_check_with("bash", text)
}

pub fn syntax_check_with(bash: &str, text: &str) -> Option<String> {
    let mut child = Command::new(bash)
        .arg("-n")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let body = Zeroizing::new(text.as_bytes().to_vec());
    let writer = thread::spawn(move || {
        let _ = stdin.write_all(&body);
    });
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    if out.status.success() {
        return None;
    }
    // only the line number leaves this function, never bash's text (it may
    // quote the offending secret line)
    let err = String::from_utf8_lossy(&out.stderr);
    Some(match line_number(&err) {
        Some(n) => format!("syntax error near line {n}"),
        None => "syntax error".into(),
    })
}

/// The `N` of the first `line N:` in bash's message.
fn line_number(stderr: &str) -> Option<usize> {
    let first = stderr.lines().next()?;
    let rest = &first[first.find("line ")? + 5..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

// ----------------------------------------------------------------- session

pub enum Outcome {
    /// Stored under this name (a conflict copy has another name).
    Saved(String),
    Unchanged,
}

type Fingerprint = Option<Vec<u8>>;

/// sha256 of what sits in the store for `name` (age file, else plain file).
pub(super) fn fingerprint(ctx: &Ctx, name: &str) -> io::Result<Fingerprint> {
    for p in [
        ctx.paths.store.join(format!("{name}.age")),
        ctx.paths.store.join(name),
    ] {
        match fs::read(&p) {
            Ok(b) => return Ok(Some(Sha256::digest(&b).to_vec())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

pub(super) fn busy(name: &str, e: store::LockError) -> EeError {
    match e {
        store::LockError::Busy => EeError::new(
            Exit::Error,
            format!("{name} is being edited (or written) by another ee"),
        ),
        other => EeError::new(Exit::Error, format!("{name}: {other}")),
    }
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(super) fn child_env() -> Vec<CString> {
    std::env::vars_os()
        .filter(|(k, _)| !k.as_bytes().starts_with(b"MAGIC_EE_KEY"))
        .filter_map(|(k, v)| {
            let mut b = k.as_bytes().to_vec();
            b.push(b'=');
            b.extend_from_slice(v.as_bytes());
            CString::new(b).ok()
        })
        .collect()
}

/// Starts the editor with an empty signal mask (std children inherit the
/// blocked one) and the terminal (or stderr for stdout) as stdio.
fn spawn_editor(argv: &[String], tty: Option<&File>) -> Result<Pid, String> {
    use nix::spawn::{PosixSpawnAttr, PosixSpawnFileActions, PosixSpawnFlags, posix_spawnp};
    let e = |e: nix::errno::Errno| e.to_string();
    let mut attr = PosixSpawnAttr::init().map_err(e)?;
    attr.set_sigmask(&SigSet::empty()).map_err(e)?;
    let mut def = SigSet::empty();
    def.add(Signal::SIGPIPE);
    attr.set_sigdefault(&def).map_err(e)?;
    attr.set_flags(
        PosixSpawnFlags::POSIX_SPAWN_SETSIGMASK | PosixSpawnFlags::POSIX_SPAWN_SETSIGDEF,
    )
    .map_err(e)?;
    let mut fa = PosixSpawnFileActions::init().map_err(e)?;
    match tty {
        Some(t) => {
            for fd in 0..3 {
                fa.add_dup2(t.as_raw_fd(), fd).map_err(e)?;
            }
        }
        // no terminal: the editor must not write into ee's eval stdout
        None => fa.add_dup2(2, 1).map_err(e)?,
    }
    let args: Vec<CString> = argv
        .iter()
        .map(|a| CString::new(a.as_str()).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    posix_spawnp(&args[0], &fa, &attr, &args, &child_env()).map_err(e)
}

type Slot = Arc<Mutex<Option<TempGuard>>>;

/// Watches TERM/HUP while an editor runs: kill the child, wipe, exit 128+n.
struct Watch {
    done: Arc<AtomicBool>,
    /// Editor pid (0: none running); spawn and store happen under this lock.
    child: Arc<Mutex<i32>>,
    handle: Option<thread::JoinHandle<()>>,
    set: SigSet,
}

impl Watch {
    fn start(slot: Slot) -> Result<Watch, EeError> {
        let mut set = SigSet::empty();
        for s in [
            Signal::SIGINT,
            Signal::SIGQUIT,
            Signal::SIGTERM,
            Signal::SIGHUP,
        ] {
            set.add(s);
        }
        set.thread_block()
            .map_err(|e| EeError::new(Exit::Error, format!("signal mask: {e}")))?;
        let done = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(0i32));
        let (d, c) = (done.clone(), child.clone());
        let waiter = set;
        let handle = thread::spawn(move || {
            loop {
                let Ok(sig) = waiter.wait() else { return };
                if d.load(Ordering::SeqCst) {
                    // `stop` wakes us with a HUP. Leave only on that one: after
                    // a late INT it would stay pending and kill ee on unblock.
                    if sig == Signal::SIGHUP {
                        return;
                    }
                    continue;
                }
                // Held until exit: a spawn that is still storing its pid
                // finishes first, so the editor is always seen and killed.
                let running = c.lock().unwrap_or_else(|e| e.into_inner());
                let pid = *running;
                // INT and QUIT reach a running editor through the terminal;
                // without one (a prompt is open) they abort like TERM.
                if pid > 0 && matches!(sig, Signal::SIGINT | Signal::SIGQUIT) {
                    continue;
                }
                if pid > 0 {
                    let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);
                    thread::sleep(Duration::from_millis(100));
                    let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
                }
                drop(slot.lock().unwrap_or_else(|e| e.into_inner()).take());
                std::process::exit(128 + sig as i32);
            }
        });
        Ok(Watch {
            done,
            child,
            handle: Some(handle),
            set,
        })
    }

    fn stop(mut self) {
        self.done.store(true, Ordering::SeqCst);
        let _ = kill(Pid::this(), Signal::SIGHUP);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        // An INT that came with the HUP can still be pending (the lower number
        // is taken first) and would kill ee on unblock instead of letting it
        // report the editor. Sending one more makes the wait return at once.
        for sig in [Signal::SIGINT, Signal::SIGQUIT] {
            let mut one = SigSet::empty();
            one.add(sig);
            if kill(Pid::this(), sig).is_ok() {
                let _ = one.wait();
            }
        }
        let _ = self.set.thread_unblock();
    }
}

fn run_editor(argv: &[String], tty: Option<&File>, child: &Mutex<i32>) -> Result<(), EeError> {
    let pid = {
        let mut slot = child.lock().unwrap_or_else(|e| e.into_inner());
        let pid = spawn_editor(argv, tty).map_err(|m| {
            EeError::new(
                Exit::Error,
                format!(
                    "cannot start editor `{}`: {m}",
                    argv.first().map_or("", |s| s)
                ),
            )
        })?;
        *slot = pid.as_raw();
        pid
    };
    let st = waitpid(pid, None);
    *child.lock().unwrap_or_else(|e| e.into_inner()) = 0;
    match st {
        Ok(WaitStatus::Exited(_, 0)) => Ok(()),
        Ok(WaitStatus::Exited(_, n)) => Err(EeError::new(
            Exit::Error,
            format!("editor exited with status {n}; nothing saved"),
        )),
        Ok(other) => Err(EeError::new(
            Exit::Error,
            format!("editor stopped abnormally ({other:?}); nothing saved"),
        )),
        Err(e) => Err(EeError::new(
            Exit::Error,
            format!("waiting for editor: {e}"),
        )),
    }
}

fn is_text(b: &[u8]) -> Option<&str> {
    if b.contains(&0) {
        return None;
    }
    std::str::from_utf8(b).ok()
}

fn choose(prompt: &dyn Prompt, q: &str, opts: &[&str]) -> Option<usize> {
    if !interactive() {
        return None;
    }
    prompt.choose(q, opts).ok().flatten()
}

fn aborted() -> EeError {
    EeError::new(Exit::Error, "aborted; nothing saved")
}

/// One edit of `name`. `original` is the current content (`None`: new file).
/// `start` is the store fingerprint taken under the caller's lock; `force`
/// saves even without a change (plain file being encrypted). The caller holds
/// the name's lock and passes the unlocked `keys`.
pub fn edit_session(
    ctx: &Ctx,
    name: &str,
    original: Option<Zeroizing<Vec<u8>>>,
    start: &Fingerprint,
    keys: &[MasterKey],
    force: bool,
    prompt: &dyn Prompt,
) -> Result<Outcome, EeError> {
    let cmd = editor_choice(
        std::env::var("VISUAL").ok().as_deref(),
        std::env::var("EDITOR").ok().as_deref(),
    );
    gui_wait_check(&cmd).map_err(|m| EeError::new(Exit::Error, m))?;
    let (base, on_disk) = base_from_env(&ctx.paths.store)?;
    if on_disk {
        eprintln!("warning: editing in {} (not memory-backed)", base.display());
    }
    wipe_stale(&base);
    let guard = TempGuard::create(&base, name).map_err(err_io)?;
    let path = guard.file().to_path_buf();
    guard
        .write(original.as_deref().map_or(&[][..], |v| &v[..]))
        .map_err(err_io)?;
    let slot: Slot = Arc::new(Mutex::new(Some(guard)));
    let watch = Watch::start(slot.clone())?;
    let tty = if interactive() {
        OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .ok()
    } else {
        None
    };
    let argv = editor_argv(&cmd, &path);
    // a panic must not leave plaintext behind: wipe, then rethrow
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        session_loop(
            ctx,
            name,
            original.as_deref().map_or(&[][..], |v| &v[..]),
            start,
            keys,
            force,
            prompt,
            &argv,
            &path,
            tty.as_ref(),
            &watch.child,
        )
    }));
    drop(slot.lock().unwrap_or_else(|e| e.into_inner()).take());
    watch.stop();
    match result {
        Ok(r) => r,
        Err(p) => std::panic::resume_unwind(p),
    }
}

#[allow(clippy::too_many_arguments)]
fn session_loop(
    ctx: &Ctx,
    name: &str,
    original: &[u8],
    start: &Fingerprint,
    keys: &[MasterKey],
    force: bool,
    prompt: &dyn Prompt,
    argv: &[String],
    path: &Path,
    tty: Option<&File>,
    child: &Mutex<i32>,
) -> Result<Outcome, EeError> {
    loop {
        run_editor(argv, tty, child)?;
        let new = Zeroizing::new(
            fs::read(path)
                .map_err(|e| EeError::new(Exit::Error, format!("edited file is gone: {e}")))?,
        );
        if !force && new.as_slice() == original {
            return Ok(Outcome::Unchanged);
        }
        if new.len() > crypt::MAX_LEN {
            match choose(
                prompt,
                "content is too large to store",
                &["edit again", "abort"],
            ) {
                Some(0) => continue,
                _ => {
                    return Err(EeError::new(
                        Exit::Error,
                        "content too large; nothing saved",
                    ));
                }
            }
        }
        if let Some(text) = is_text(&new)
            && let Some(finding) = syntax_check(text)
        {
            eprintln!("warning: shell syntax check: {finding}");
            match choose(
                prompt,
                "the file has a shell syntax error",
                &["edit again", "save anyway", "abort"],
            ) {
                Some(0) => continue,
                Some(2) => return Err(aborted()),
                _ => {} // save anyway (also without a terminal: never lose the edit)
            }
        }
        let mut target = name.to_string();
        let now = fingerprint(ctx, name).map_err(err_io)?;
        if now != *start {
            let conflict = format!("{name}-conflict-{}", unix_time());
            let pick = choose(
                prompt,
                &format!("{name} changed on disk while you edited"),
                &["overwrite", &format!("save as {conflict}"), "abort"],
            );
            match pick {
                Some(0) => {}
                Some(2) => return Err(aborted()),
                _ => {
                    if ctx.paths.store.join(format!("{conflict}.age")).exists() {
                        return Err(EeError::new(Exit::Error, format!("{conflict} exists")));
                    }
                    target = conflict;
                }
            }
        }
        let sealed = crypt::seal(&target, &new, &keys[0])?;
        store::atomic_write(
            &ctx.paths.store,
            &format!("{target}.age"),
            &sealed,
            FailPoint::None,
        )
        .map_err(err_io)?;
        return Ok(Outcome::Saved(target));
    }
}

// ---------------------------------------------------------------- commands

/// `ee new <name>`: edit an empty file; an empty result creates nothing.
pub fn run_new(ctx: &mut Ctx, name: &str) -> Result<(), EeError> {
    let prompt = TtyPrompt;
    let os = keycmd::store_from_env();
    keycmd::ensure_key(ctx, &prompt, os.as_deref())?;
    let exists = |ctx: &Ctx| {
        ctx.entry(name).is_some() || ctx.paths.store.join(format!("{name}.age")).exists()
    };
    if exists(ctx) {
        return Err(EeError::new(Exit::Error, format!("{name} already exists")));
    }
    let _lock = store::lock(&ctx.paths.store, name).map_err(|e| busy(name, e))?;
    if exists(ctx) {
        return Err(EeError::new(Exit::Error, format!("{name} already exists")));
    }
    let keys = super::unlock_keys(ctx, &prompt)?;
    match edit_session(ctx, name, None, &None, &keys, false, &prompt)? {
        Outcome::Saved(n) => {
            super::record_key_id(ctx, &keys[0]);
            eprintln!("created {n}");
        }
        Outcome::Unchanged => eprintln!("empty; {name} not created"),
    }
    Ok(())
}

/// `ee edit <name>`. A plain file is saved encrypted as `<name>.age` and the
/// plain original is wiped.
pub fn run_edit(ctx: &mut Ctx, name: Option<&str>) -> Result<(), EeError> {
    let Some(name) = name else {
        return Err(EeError::new(Exit::Usage, "usage: ee edit <name>"));
    };
    run_edit_with(ctx, name, None)
}

/// `run_edit` for a known name; `held` keys (the picker's) skip the unlock.
pub fn run_edit_with(ctx: &mut Ctx, name: &str, held: Option<&[MasterKey]>) -> Result<(), EeError> {
    let Some(kind) = ctx.entry(name).map(|e| e.kind) else {
        return Err(EeError::new(
            Exit::Error,
            format!("no env file named {name:?} (try `ee ls`)"),
        ));
    };
    let prompt = TtyPrompt;
    if kind == Kind::Plain {
        let os = keycmd::store_from_env();
        keycmd::ensure_key(ctx, &prompt, os.as_deref())?;
    }
    let _lock = store::lock(&ctx.paths.store, name).map_err(|e| busy(name, e))?;
    let start = fingerprint(ctx, name).map_err(err_io)?;
    let unlocked;
    let keys: &[MasterKey] = match held {
        Some(k) if !k.is_empty() => k,
        _ => {
            unlocked = super::unlock_keys(ctx, &prompt)?;
            &unlocked
        }
    };
    let original = match kind {
        Kind::Age => {
            let bytes = fs::read(ctx.paths.store.join(format!("{name}.age"))).map_err(err_io)?;
            match crypt::open(name, &bytes, keys) {
                Ok((c, _)) => c,
                Err(e) => {
                    let msg = unlock::explain(&e, &ctx.store_key_id(), &keys[0].id());
                    return Err(EeError {
                        msg,
                        ..EeError::from(e)
                    });
                }
            }
        }
        Kind::Plain => {
            eprintln!("{name} is not encrypted; it will be saved encrypted as {name}.age");
            Zeroizing::new(fs::read(ctx.paths.store.join(name)).map_err(err_io)?)
        }
    };
    match edit_session(
        ctx,
        name,
        Some(original),
        &start,
        keys,
        kind == Kind::Plain,
        &prompt,
    )? {
        Outcome::Unchanged => eprintln!("unchanged"),
        Outcome::Saved(target) => {
            if kind == Kind::Plain && target == name {
                let file = format!("{name}.age");
                let back = fs::read(ctx.paths.store.join(&file)).map_err(err_io)?;
                crypt::open(name, &back, keys)?;
                wipe_file(&ctx.paths.store.join(name));
                let _ = fs::File::open(&ctx.paths.store).and_then(|d| d.sync_all());
                eprintln!("encrypted {name} as {file}; plain file wiped");
            } else {
                eprintln!("saved {target}");
            }
        }
    }
    ctx.reload();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn mkdir(p: &Path, mode: u32) {
        fs::create_dir_all(p).unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn env<'a>(runtime: Option<&'a Path>, shm: &'a Path, uid: u32) -> BaseEnv<'a> {
        BaseEnv {
            runtime,
            shm,
            tmpdir: PathBuf::from("/tmp"),
            allow_disk: false,
            macos: false,
            uid,
        }
    }

    #[test]
    fn temp_base_cases() {
        let t = tmp();
        let (run, shm) = (t.path().join("run"), t.path().join("shm"));
        let me = fs::metadata(t.path()).unwrap().uid();
        mkdir(&run, 0o700);
        mkdir(&shm, 0o1777);
        assert_eq!(
            temp_base(&env(Some(&run), &shm, me)),
            Ok((run.clone(), false))
        );
        // foreign owner or loose mode: fall back to shm
        assert_eq!(
            temp_base(&env(Some(&run), &shm, me + 1)),
            Ok((shm.clone(), false))
        );
        mkdir(&run, 0o755);
        assert_eq!(
            temp_base(&env(Some(&run), &shm, me)),
            Ok((shm.clone(), false))
        );
        // neither: refused unless disk is allowed
        let gone = t.path().join("none");
        assert_eq!(temp_base(&env(None, &gone, me)), Err(NeedDiskTmp));
        let mut e = env(None, &gone, me);
        e.allow_disk = true;
        assert_eq!(temp_base(&e), Ok((PathBuf::from("/tmp"), true)));
        let mut e = env(Some(&run), &shm, me);
        e.macos = true;
        assert_eq!(temp_base(&e), Ok((PathBuf::from("/tmp"), true)));
    }

    #[test]
    fn editor_choice_order() {
        assert_eq!(editor_choice(Some("a"), Some("b")), "a");
        assert_eq!(editor_choice(None, Some("b")), "b");
        assert_eq!(editor_choice(Some(""), None), "vi");
        assert_eq!(editor_choice(None, None), "vi");
    }

    #[test]
    fn editor_argv_flags() {
        let p = Path::new("/r/f");
        let vim = editor_argv("vim -u NONE", p);
        assert_eq!(
            vim,
            [
                "sh",
                "-c",
                "vim -u NONE -n -i NONE --cmd 'set nobackup nowritebackup noundofile' \"$@\"",
                "vim",
                "/r/f"
            ]
        );
        assert_eq!(editor_argv("nvim", p)[3], "nvim");
        assert!(editor_argv("nvim", p)[2].contains("-n -i NONE"));
        for e in ["vi", "nano", "hx"] {
            assert_eq!(editor_argv(e, p), [e, "/r/f"]);
        }
    }

    #[test]
    fn gui_needs_wait() {
        for c in ["code", "subl", "zed", "/usr/bin/code"] {
            assert!(gui_wait_check(c).is_err(), "{c}");
        }
        for c in ["code --wait", "code -w", "gedit -w", "vim"] {
            assert!(gui_wait_check(c).is_ok(), "{c}");
        }
    }

    #[test]
    fn guard_wipes() {
        let t = tmp();
        let g = TempGuard::create(t.path(), "prod").unwrap();
        g.write(b"EE_TEST_PLAINTEXT_MARKER").unwrap();
        let dir = g.dir().to_path_buf();
        fs::write(dir.join(".prod.swp"), b"EE_TEST_PLAINTEXT_MARKER").unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        drop(g);
        assert!(!dir.exists());
    }

    #[test]
    fn wipe_stale_checks_pid() {
        let t = tmp();
        let dead = t.path().join("magic-ee.dead");
        let mine = t.path().join("magic-ee.mine");
        for d in [&dead, &mine] {
            mkdir(d, 0o700);
        }
        fs::write(dead.join(PID_FILE), "2147483646").unwrap();
        fs::write(dead.join("f"), "x").unwrap();
        fs::write(mine.join(PID_FILE), std::process::id().to_string()).unwrap();
        wipe_stale(t.path());
        assert!(!dead.exists());
        assert!(mine.exists());
    }

    #[test]
    fn sweepable_predicate() {
        assert!(sweepable(1000, 1000, 0o40700, true));
        assert!(!sweepable(1001, 1000, 0o40700, true));
        assert!(!sweepable(1000, 1000, 0o40755, true));
        assert!(!sweepable(1000, 1000, 0o40710, true));
        assert!(!sweepable(1000, 1000, 0o100600, false));
    }

    #[test]
    fn wipe_stale_skips_loose_mode_and_symlinked_dir() {
        let t = tmp();
        let loose = t.path().join("magic-ee.loose");
        mkdir(&loose, 0o755);
        fs::write(loose.join(PID_FILE), "2147483646").unwrap();
        fs::write(loose.join("f"), "keep").unwrap();
        let real = t.path().join("victimdir");
        mkdir(&real, 0o700);
        fs::write(real.join(PID_FILE), "2147483646").unwrap();
        fs::write(real.join("victim"), "keep").unwrap();
        std::os::unix::fs::symlink(&real, t.path().join("magic-ee.link")).unwrap();
        wipe_stale(t.path());
        assert_eq!(fs::read_to_string(loose.join("f")).unwrap(), "keep");
        assert_eq!(fs::read_to_string(real.join("victim")).unwrap(), "keep");
        assert!(real.join(PID_FILE).exists());
    }

    #[test]
    fn wipe_stale_does_not_follow_symlinks_inside() {
        let t = tmp();
        let victim = t.path().join("victim");
        fs::write(&victim, "precious").unwrap();
        let outside = t.path().join("outside");
        mkdir(&outside, 0o700);
        fs::write(outside.join("o"), "keep").unwrap();
        let d = t.path().join("magic-ee.dead");
        mkdir(&d, 0o700);
        fs::write(d.join(PID_FILE), "2147483646").unwrap();
        std::os::unix::fs::symlink(&victim, d.join("lnk")).unwrap();
        std::os::unix::fs::symlink(&outside, d.join("sub")).unwrap();
        wipe_stale(t.path());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "precious");
        assert_eq!(fs::read_to_string(outside.join("o")).unwrap(), "keep");
        assert!(!d.join("lnk").exists());
        assert!(!d.exists());
    }

    #[test]
    fn syntax_check_cases() {
        let f = syntax_check("export SECRET_VALUE=(\n").unwrap();
        assert!(!f.contains("SECRET_VALUE"), "{f}");
        assert!(f.starts_with("syntax error"), "{f}");
        assert_eq!(line_number("bash: line 3: syntax error near `x'"), Some(3));
        assert_eq!(line_number("bash: oops"), None);
        assert!(syntax_check("export A=(").is_some());
        assert!(syntax_check("export A=1\n").is_none());
    }

    #[test]
    fn syntax_check_passes_text_on_stdin() {
        let t = tmp();
        let (argv, body) = (t.path().join("argv"), t.path().join("body"));
        let stub = t.path().join("bash");
        fs::write(
            &stub,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\ncat > {}\n",
                argv.display(),
                body.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(syntax_check_with(stub.to_str().unwrap(), "export S=secret\n").is_none());
        assert_eq!(fs::read_to_string(&argv).unwrap().trim(), "-n");
        assert_eq!(fs::read_to_string(&body).unwrap(), "export S=secret\n");
    }
}
