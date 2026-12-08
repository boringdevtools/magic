//! magic env exec: run a command with decrypted env files, contents passed
//! through inherited pipes (fd 3, 4, ...), never argv or a file.

use std::ffi::CString;
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd};
use std::thread;

use nix::errno::Errno;
use nix::sys::signal::{SigSet, Signal};
use nix::sys::wait::{WaitStatus, waitpid};
use zeroize::Zeroizing;

use super::emit::{EeError, Exit};
use super::store::Kind;
use super::unlock::TtyPrompt;
use super::{Ctx, edit, open_entry};

/// Pipe with close-on-exec on both ends. macOS has no `pipe2`: set the flag
/// right after `pipe` (a fork in between may leak the fds to that child only).
#[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
fn cloexec_pipe() -> nix::Result<(OwnedFd, OwnedFd)> {
    nix::unistd::pipe2(nix::fcntl::OFlag::O_CLOEXEC)
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
fn cloexec_pipe() -> nix::Result<(OwnedFd, OwnedFd)> {
    use nix::fcntl::{F_SETFD, FdFlag, fcntl};
    let (r, w) = nix::unistd::pipe()?;
    fcntl(&r, F_SETFD(FdFlag::FD_CLOEXEC))?;
    fcntl(&w, F_SETFD(FdFlag::FD_CLOEXEC))?;
    Ok((r, w))
}

/// `set -a; eval "$(cat <&3)"; ...; exec "$@"` for `n_files` files.
pub fn script(n_files: usize) -> String {
    let mut s = String::from("set -a; ");
    for i in 0..n_files {
        s.push_str(&format!("eval \"$(cat <&{})\"; ", 3 + i));
    }
    s.push_str("exec \"$@\"");
    for i in 0..n_files {
        s.push_str(&format!(" {}<&-", 3 + i));
    }
    s
}

fn spawn(shell: &str, args: &[String], fds: &[OwnedFd]) -> Result<nix::unistd::Pid, Errno> {
    use nix::spawn::{PosixSpawnAttr, PosixSpawnFileActions, PosixSpawnFlags, posix_spawnp};
    let mut attr = PosixSpawnAttr::init()?;
    // std children inherit the blocked INT/TERM mask; start with an empty one
    attr.set_sigmask(&SigSet::empty())?;
    let mut def = SigSet::empty();
    def.add(Signal::SIGPIPE);
    attr.set_sigdefault(&def)?;
    attr.set_flags(
        PosixSpawnFlags::POSIX_SPAWN_SETSIGMASK | PosixSpawnFlags::POSIX_SPAWN_SETSIGDEF,
    )?;
    let mut fa = PosixSpawnFileActions::init()?;
    // via staging fds above every pipe fd, so no source fd is overwritten by
    // an earlier dup2
    let n = fds.len() as i32;
    let stage = fds
        .iter()
        .map(|f| f.as_raw_fd())
        .max()
        .unwrap_or(2)
        .max(2 + n)
        + 1;
    for (i, fd) in fds.iter().enumerate() {
        fa.add_dup2(fd.as_raw_fd(), stage + i as i32)?;
    }
    for i in 0..n {
        fa.add_dup2(stage + i, 3 + i)?;
        fa.add_close(stage + i)?;
    }
    let mut argv = vec![shell.to_string(), "-c".into(), script(fds.len())];
    argv.push("magic-ee-exec".into());
    argv.extend_from_slice(args);
    let argv: Vec<CString> = argv
        .iter()
        .map(|a| CString::new(a.as_str()).map_err(|_| Errno::EINVAL))
        .collect::<Result<_, _>>()?;
    posix_spawnp(&argv[0], &fa, &attr, &argv, &edit::child_env())
}

fn fail(msg: impl Into<String>) -> EeError {
    EeError::new(Exit::Error, msg)
}

pub fn run(ctx: &Ctx, names: &[String], cmd: &[String]) -> Result<(), EeError> {
    for n in names {
        match ctx.entry(n).map(|e| e.kind) {
            None => return Err(fail(format!("no env file named {n:?} (try `ee ls`)"))),
            Some(Kind::Plain) => return Err(fail(format!("{n} is plain, run ee migrate"))),
            Some(Kind::Age) => {}
        }
    }
    let prompt = TtyPrompt;
    let mut contents: Vec<Zeroizing<Vec<u8>>> = vec![];
    for n in names {
        contents.push(open_entry(ctx, n, &prompt)?);
    }
    let mut readers = vec![];
    let mut writers = vec![];
    for _ in &contents {
        let (r, w) = cloexec_pipe().map_err(|e| fail(format!("pipe: {e}")))?;
        readers.push(r);
        writers.push(File::from(w));
    }
    let pid = match spawn("bash", cmd, &readers) {
        Err(Errno::ENOENT) => spawn("sh", cmd, &readers),
        r => r,
    }
    .map_err(|e| {
        fail(format!(
            "cannot start {}: {e}",
            cmd.first().map_or("", |s| s)
        ))
    })?;
    drop(readers);
    let threads: Vec<_> = writers
        .into_iter()
        .zip(contents)
        .map(|(mut w, c)| {
            thread::spawn(move || {
                let _ = w.write_all(&c);
            })
        })
        .collect();
    let st = waitpid(pid, None);
    // join only finished writers: a stuck one must not block the exit
    for t in threads {
        if t.is_finished() {
            let _ = t.join();
        }
    }
    let code = match st {
        Ok(WaitStatus::Exited(_, n)) => n,
        Ok(WaitStatus::Signaled(_, s, _)) => 128 + s as i32,
        Ok(other) => return Err(fail(format!("command stopped abnormally ({other:?})"))),
        Err(e) => return Err(fail(format!("waiting for command: {e}"))),
    };
    std::process::exit(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_text() {
        assert_eq!(script(1), "set -a; eval \"$(cat <&3)\"; exec \"$@\" 3<&-");
        assert_eq!(
            script(2),
            "set -a; eval \"$(cat <&3)\"; eval \"$(cat <&4)\"; exec \"$@\" 3<&- 4<&-"
        );
    }
}
