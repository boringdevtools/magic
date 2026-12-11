# ee secrets, round 4: spike results (T0)

Scratch crate outside the repo (`cargo new --lib spike`), same pins as the plan header, `#![forbid(unsafe_code)]`, rustc 1.97.0, Ubuntu container running as root. Shell snippets ran from Rust `#[test]`s (`Command::new(sh).args(["-c", code])`) with a stub `magic` on `PATH`. Installed for the spike: `zsh` 5.9 and `fish` 3.7.0 (`apt-get`), `dbus` + `gnome-keyring` (private session bus, login keyring unlocked with a test password), `keyutils`, rustup targets `x86_64-unknown-linux-musl` and `aarch64-apple-darwin`. Later tasks read this note first; it overrides the plan where they differ.

## Results

| item                      | result                                    | evidence                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | change to this plan                                                                                                                                                       |
| ------------------------- | ----------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| S1 bash                   | **pass**                                  | bash 5.2.21 and `sh` (dash): `ok` → `A=[x y] B=[q'q] rc=0`; stub exit 3 (with or without output) → nothing set, rc 3; empty → rc 0; last evaluated line `false` → rc 1; `set -eu` + `ee prod \|\| rc=$?` → same results, bare `ee` under `set -e` exits the script on rc 3 (normal `set -e`); `set -x`: trace is `+ ee prod`, `case`, `local …`, `set +x`, `return 0`, no value; no-arg call under `set -u` works; `ee decrypt prod` prints, evaluates nothing. Child sees `MAGIC_EE_WRAP=2`                                                                                                                                                                                                                     | none; bash 3.2 not available here **[U]**                                                                                                                                 |
| S2 zsh                    | **pass**                                  | zsh 5.9, same wrapper text and same cases as S1: all identical; xtrace shows `case 569Xx (*x*)`, `set +x`, `return 0`, no value                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | none                                                                                                                                                                      |
| S2 fish                   | **fail → fixed**                          | 2.5 wrapper: stub prints a line then exits 3 → `A` **set**, rc 3 (`source` reads the stream regardless); last line `false` → rc 0; `set fish_trace 1` → trace shows `export 'A=x y'` and `set -gx B q\'q` (**leak**). Capture variant below: all S1 cases pass (exit 3 with output → nothing set; `false` → rc 1; values with an empty line kept; `fish_trace` shows only `contains …` and `set -l fish_trace`)                                                                                                                                                                                                                                                                                                  | T7: use the fish wrapper below; its `fail` and `trace` cases now apply to fish too. Section "Risks": the fish prefix/status caveat is gone                                |
| S3 stale line             | **pass**                                  | old `ee() { eval "$(command magic env "$@")"; }` in bash and zsh and old fish `eval (command magic env $argv)`: message on stderr, nothing set, rc 1. (Through the new fish wrapper: rc 1 as well; through 2.5 fish: rc 0)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | none                                                                                                                                                                      |
| S4 age 0.12.1             | **pass** (API differs in detail)          | compiles with `default-features = false`; calls and error variants below. Wrong key = `DecryptionFailed` (not `NoMatchingKeys`); one `decrypt()` with identities `[wrong, right]` → `Err(DecryptionFailed)` (age stops at the first stanza error): one `Decryptor` per key. Debug build: log_n 10 ≈ 150 ms, log_n 18 ≈ 21 s per seal/open; release: 3 ms / 0.54 s; debug with the profile override below: 4 ms / 0.6 s                                                                                                                                                                                                                                                                                           | T1: add `.cargo/config.toml` with the profile override (root `Cargo.toml` is template-owned). T2: error mapping below                                                     |
| S5 linux-keyutils 0.2.5   | **pass, with a possession caveat**        | container (root, default session): `User`, `Session`, `UserSession` rings: add, `set_timeout(60)`, search, read, `invalidate` all `Ok`; search right after invalidate → `Err(KeyRevoked)`; `Process` ring with `create=false` → `KeyDoesNotExist`. Second process reads the key; uid 65534 (no session keyring) the same. Under `keyctl session -` (session keyring without `@u`): search → `AccessDenied`, `add_key` → Ok but `set_timeout` → `AccessDenied`, so the key stays **without timeout** (`/proc/keys`: `perm`). New keys have perms `0x3f010000` (possessor all, user view)                                                                                                                          | T6: put sequence below (placeholder, timeout, unlink on failure, then `update`); every error = miss                                                                       |
| S6 secret-service 6.0.0   | **pass** (live)                           | `rt-tokio` + `crypto-rust` on gnome-keyring: connect(Dh), default collection, `is_locked`, `create_item(replace)`, collection and service search, `get_secret`, `delete` all Ok. Locked collection: service search returns it in `locked`, `get_secret` → `Zbus(MethodError("org.freedesktop.Secret.Error.IsLocked"))`, `ensure_unlocked()` → `Err(Locked)` immediately (no prompt). `blocking::SecretService::connect` → `Err(Zbus(Unsupported))` under `rt-tokio`. Runtime without `enable_io` → panic "IO is disabled". No bus → `Zbus(Connection(NotFound))` at once. `cargo check` and `cargo build --target x86_64-unknown-linux-musl` pass (static-pie)                                                   | T6: async API in `new_current_thread().enable_all()`; prompt only through `Collection::unlock()`. Release builds keep `keyring`. A prompt on a real desktop stays **[U]** |
| S7 nix 0.31               | **pass**                                  | all calls below compile under `forbid(unsafe_code)` and run: `umask` returns the old mask (`/proc` then shows `Umask: 0077`), `setrlimit(RLIMIT_CORE, 0, 0)`, `prctl::set_dumpable(false)`, second `Flock::lock(.., LockExclusiveNonblock)` on another open → `Err(EAGAIN)`, after `unlock()` → Ok; `kill(self, None)` Ok, `kill(999999, None)` → `ESRCH`; INT/TERM blocked in `main` before any thread, `SigSet::wait` in a helper thread, `kill(getpid(), SIGTERM)` → `Ok(SIGTERM)`                                                                                                                                                                                                                            | none                                                                                                                                                                      |
| S8 child mask, fsync      | **fail → fixed** (mask); **pass** (fsync) | std `Command` child with INT, QUIT, TERM, HUP blocked: `SigBlk: 0000000000004007` (inherited). std source, `library/std/src/sys/process/unix/unix.rs`: "Inherit the signal mask from the parent rather than resetting it (i.e. do not call pthread_sigmask)" and, for posix_spawn, "do not call posix_spawnattr_setsigmask". `nix::spawn::posix_spawnp` with `set_sigmask(&SigSet::empty())` + `POSIX_SPAWN_SETSIGMASK`: child `SigBlk: 0000000000000000`; with `add_dup2(pipe, 3)` the child read a payload on fd 3. fsync: `library/std/src/sys/fs/unix.rs` (1.97.0) `#[cfg(target_vendor = "apple")] unsafe fn os_fsync(fd: c_int) -> c_int { libc::fcntl(fd, libc::F_FULLFSYNC) }`, used by `File::sync_all` | T9: spawn the editor with `posix_spawnp` (below), not `std::process::Command`. T13: extra fds work without `unsafe` (`add_dup2`), use fd 3, 4, …                          |
| S9 security-framework 3.7 | **compiles; runtime [U]**                 | `cargo check --all-targets --target aarch64-apple-darwin` passes with `set_generic_password`, `get_generic_password`, `delete_generic_password` (`default-features = false`). Not linked or run (no macOS SDK); Keychain prompts **[U]**                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | none                                                                                                                                                                      |

## Wrappers (S1-S3)

bash and zsh: the 2.5 text is unchanged.

```sh
ee() {
  case "${1-}" in exec|decrypt) command magic env "$@"; return;; esac
  local __ee_x='' __ee_rc=0 __ee_out=''
  case $- in *x*) __ee_x=1; set +x;; esac
  if __ee_out="$(MAGIC_EE_WRAP=2 command magic env "$@")"; then
    [ -z "$__ee_out" ] || { eval "$__ee_out"; __ee_rc=$?; }
  else __ee_rc=$?; fi
  __ee_out=''; [ -z "$__ee_x" ] || set -x
  return $__ee_rc
}
```

fish: replaces the 2.5 function. It captures before it evaluates, like bash (status checked, nothing sourced on failure or after a kill, status of the sourced code returned), and a function-local empty `fish_trace` hides the sourced lines from the trace. Needs `string collect -N` (fish ≥ 3.1; tested 3.7.0).

```fish
function ee
    contains -- "$argv[1]" exec decrypt; and begin; command magic env $argv; return; end
    set -l fish_trace
    set -l __ee_out (env MAGIC_EE_WRAP=2 magic env $argv | string collect -N)
    set -l __ee_rc $pipestatus[1]
    test $__ee_rc -eq 0; or return $__ee_rc
    test -n "$__ee_out"; or return 0
    printf '%s' $__ee_out | source
end
```

Test stub note: a stub that prints the stale line with `printf '%s\n' '<line>'` breaks out of the quotes and runs `$(magic init …)` recursively; let the stub `cat` the line from a file.

## API for later tasks (copy these)

### age 0.12.1 (T2)

```rust
use age::secrecy::SecretString;            // secrecy 0.10: SecretString::from(String)
use std::io::{Read, Write};

let mut r = age::scrypt::Recipient::new(SecretString::from(text)); // pub fn new(passphrase: SecretString) -> Self
r.set_work_factor(10);                                            // pub fn set_work_factor(&mut self, log_n: u8), panics on 0 or >= 64
let enc = age::Encryptor::with_recipients(std::iter::once(&r as &dyn age::Recipient))?; // Result<Encryptor, EncryptError>
let mut out = Vec::new();
let mut w = enc.wrap_output(&mut out)?;   // io::Result<StreamWriter<W>>
w.write_all(pt)?;
w.finish()?;                              // io::Result<W>; without it the file is truncated

let d = age::Decryptor::new(bytes)?;      // Result<Decryptor<R>, DecryptError>; new_buffered for BufRead
let mut id = age::scrypt::Identity::new(SecretString::from(text));
id.set_max_work_factor(12);               // pub fn set_max_work_factor(&mut self, max_log_n: u8)
let mut rd = d.decrypt(std::iter::once(&id as &dyn age::Identity))?; // Result<StreamReader<R>, DecryptError>
rd.read_to_end(&mut buf)?;                // payload errors arrive here as io::Error
```

`Recipient::new` and `Identity::new` each run a small scrypt benchmark (`target_scrypt_work_factor`, here 14); harmless in release. `Decryptor::decrypt(self, …)` consumes the decryptor: for several keys build a new `Decryptor` per key.

| Case                                                                  | Observed                                                                    | `CryptError`                       |
| --------------------------------------------------------------------- | --------------------------------------------------------------------------- | ---------------------------------- |
| wrong key; stanza body flipped; byte 40 (salt) flipped                | `decrypt` → `DecryptError::DecryptionFailed`                                | `Decrypt` (try the next key first) |
| file made with work factor 18, max 12                                 | `decrypt` → `ExcessiveWork { required: 18, target: 14 }`, before any scrypt | `WorkFactor`                       |
| header MAC flipped                                                    | `decrypt` → `InvalidMac`                                                    | `Damaged`                          |
| payload nonce or last byte flipped; truncated by 1 or 10 bytes        | `read_to_end` → `io::Error` kind `InvalidData`, text "decryption error"     | `Damaged`                          |
| empty input; not an age file                                          | `Decryptor::new` → `DecryptError::Io(UnexpectedEof)`                        | `Damaged`                          |
| `InvalidHeader`, `UnknownFormat`, `NoMatchingKeys` (no scrypt stanza) | not hit, same class                                                         | `Damaged`                          |

Test speed: `.cargo/config.toml` at the repo root (not template-owned; profiles in config are honoured by `cargo test` and `cargo nextest`):

```toml
# scrypt in an unoptimised test build takes ~20 s at work factor 18
[profile.dev.package.scrypt]
opt-level = 3
[profile.dev.package.salsa20]
opt-level = 3
[profile.dev.package.pbkdf2]
opt-level = 3
[profile.dev.package.sha2]
opt-level = 3
```

### linux-keyutils 0.2.5 (T6)

```rust
use linux_keyutils::{Key, KeyError, KeyRing, KeyRingIdentifier};
let ring = KeyRing::from_special_id(KeyRingIdentifier::User, false)?; // Result<KeyRing, KeyError>
let k: Key = ring.add_key(desc, b"-")?;   // add_key<D: AsRef<str>, S: AsRef<[u8]>>(&self, &D, &S); same desc replaces the payload
if k.set_timeout(secs).is_err() {         // set_timeout(&self, usize); AccessDenied when not possessed
    let _ = ring.unlink_key(k);           // @u is writable by the user, so the placeholder can be dropped
    return; // miss: cache unavailable in this session
}
k.update(&payload)?;                      // update<T: AsRef<[u8]>>(&self, &T)
let k = ring.search(desc)?;               // Result<Key, KeyError>
let v = k.read_to_vec()?;                 // Result<Vec<u8>, KeyError>: wrap in Zeroizing at once
k.invalidate()?;                          // later searches: KeyRevoked until GC, then KeyDoesNotExist
```

`KeyError` is `Copy + Debug + Display` (prints the variant name): `AccessDenied`, `KeyDoesNotExist`, `KeyRevoked`, `KeyExpired`, `QuotaExceeded`, `PermissionDenied`, `OperationNotSupported`, `Unknown(i32)`, …; treat every error as a miss. Docker's default seccomp profile (blocks `keyctl`) was not available here **[U]**.

### secret-service 6.0.0 (T6)

```rust
use secret_service::{EncryptionType, Error, SecretService};
let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?; // IO driver required
rt.block_on(async {
    tokio::time::timeout(Duration::from_secs(3), async {
        let ss = SecretService::connect(EncryptionType::Dh).await?;        // Result<SecretService<'_>, Error>
        let col = ss.get_default_collection().await?;                      // Result<Collection<'_>, Error>
        if col.is_locked().await? && should_prompt_unlock { col.unlock().await?; } // unlock() prompts; ensure_unlocked() only returns Err(Locked)
        let attrs = HashMap::from([("application", "magic"), ("service", "ee"), ("keyid", id)]);
        col.create_item(&label, attrs.clone(), secret, true, "text/plain").await?; // (label, HashMap<&str,&str>, &[u8], replace, content_type) -> Item
        let r = ss.search_items(attrs.clone()).await?;                     // SearchItemsResult { unlocked: Vec<Item>, locked: Vec<Item> }
        let v = r.unlocked.first().ok_or(Error::NoResult)?.get_secret().await?; // Vec<u8>
        for i in col.search_items(attrs).await? { i.delete().await?; }      // Collection::search_items -> Vec<Item>
        Ok::<_, Error>(v)
    }).await
});
```

`Error`: `Crypto(&str)`, `Zbus(zbus::Error)`, `ZbusFdo(..)`, `Locked`, `NoResult`, `Prompt`, `PromptDisconnected`, `Unavailable`. A locked item's `get_secret` fails with `Zbus(MethodError(…IsLocked…))`, not `Locked`: check `r.locked` first and map it to `Skip("keyring: locked")`. Do not use `secret_service::blocking` (fails with `Zbus(Unsupported)` under `rt-tokio`).

### nix 0.31, features `signal fs resource process` (T3, T5, T9, T13)

```rust
use nix::sys::stat::{umask, Mode};      umask(Mode::from_bits_truncate(0o077)) -> Mode
use nix::sys::resource::{setrlimit, Resource}; setrlimit(Resource::RLIMIT_CORE, 0, 0) -> nix::Result<()>
#[cfg(target_os = "linux")] nix::sys::prctl::set_dumpable(false) -> nix::Result<()>
use nix::sys::signal::{SigSet, Signal, kill};
let mut s = SigSet::empty(); s.add(Signal::SIGTERM); s.thread_block()?; s.wait() -> nix::Result<Signal>; s.thread_unblock()?;
kill(Pid::from_raw(pid), None) -> nix::Result<()>   // Err(Errno::ESRCH) = dead; EPERM = alive, other user
use nix::fcntl::{Flock, FlockArg};
Flock::lock(file, FlockArg::LockExclusiveNonblock) -> Result<Flock<File>, (File, Errno)> // busy: EAGAIN (EWOULDBLOCK)
flock.unlock() -> Result<File, (Flock<File>, Errno)>  // or drop
```

Spawn with a clean signal mask (T9 editor; T13 extra fds), Linux and Apple:

```rust
use nix::spawn::{posix_spawnp, PosixSpawnAttr, PosixSpawnFileActions, PosixSpawnFlags};
use nix::sys::wait::{waitpid, WaitStatus};
let mut attr = PosixSpawnAttr::init()?;
attr.set_sigmask(&SigSet::empty())?;
let mut def = SigSet::empty(); def.add(Signal::SIGPIPE); attr.set_sigdefault(&def)?; // as std does
attr.set_flags(PosixSpawnFlags::POSIX_SPAWN_SETSIGMASK | PosixSpawnFlags::POSIX_SPAWN_SETSIGDEF)?;
let mut fa = PosixSpawnFileActions::init()?;
fa.add_dup2(tty.as_raw_fd(), 0)?; // 1, 2 likewise; T13: fa.add_dup2(pipe_r.as_raw_fd(), 3)?
let envp: Vec<CString> = /* std::env::vars_os() minus MAGIC_EE_KEY*, as "K=V" */;
let pid = posix_spawnp(&CString::new("sh")?, &fa, &attr, &argv /* Vec<CString> */, &envp)?;
let st = waitpid(pid, None)?;            // WaitStatus::Exited(_, code) | Signaled(..)
```

Pipes for the child must be close-on-exec in the parent, or the child holds the write end and never sees EOF (the spike hung): `nix::unistd::pipe2(OFlag::O_CLOEXEC)` on Linux; on Apple `pipe()` then `fcntl(&fd, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))` (`pipe2` does not exist there). `add_dup2` clears the flag on the target fd.

### security-framework 3.7 (T6, macOS)

```rust
use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};
set_generic_password(service: &str, account: &str, password: &[u8]) -> security_framework::base::Result<()>
get_generic_password(service: &str, account: &str) -> Result<Vec<u8>>
delete_generic_password(service: &str, account: &str) -> Result<()>
```

## Still unverified

bash 3.2; fish < 3.7; Docker seccomp and SSH sessions for the kernel keyring; a Secret Service prompt on a real desktop; Keychain at run time; every `op` flag.

## T0: op document JSON (ee sync bidir)

UNVERIFIED: no real `op` here; shapes derived from the 1Password CLI v2 docs.

- `op document list --format json`: array of item summaries `{"id","title","version":N,"vault":{"id","name"},"last_edited_by","created_at","updated_at"}` (same as `op item list`).
- `op document create --format json`: camelCase `{"uuid","createdAt","updatedAt","vaultUuid"}`, no version.
- `op document edit`: no JSON with a version (treated as empty).

Conclusion: list carries `version` (assumed), so no per-name `item get`. Create/edit output carries no version, so D5 stays off (post-write `item get` kept). Fixture tests in `op.rs` (`parse_list_document_fixture`, `parse_create_document_fixture`) pass with the existing parsers.
