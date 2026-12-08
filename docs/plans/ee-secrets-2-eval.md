# ee secrets, round 2: evaluation and decisions

Input: `ee-secrets-1-study.md`. Output: every decision round 3 needs. No code changed.
Marks: **[V]** verified here on 2026-12-08 (crates.io API, scratch builds, local `age` 1.1.1, vim 9.1, repo files);
**[U]** not verifiable here (zsh/fish cannot be installed, no macOS, no `op`, no Secret Service; the guard hook
blocks scripts that `eval` command output, so no wrapper snippet was executed).

## 1. Critique of round 1

| #   | Finding                                                                                                                                                                                                                                                                                                                                                                                                                      |
| --- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| C1  | Gap: the symmetric age form was named ("scrypt mode has no forgery problem") but not evaluated. A random 256-bit key used as the age passphrase with a low scrypt work factor gives authenticated files that `age -d` still opens. Tested **[V]**: age `0.11.5`, `0.12.1`, `0.13.0` write `-> scrypt <salt> 10`; decrypt takes 4 ms; age CLI 1.1.1 decrypts all three; the crates decrypt a CLI file (work factor 18, 0.6 s) |
| C2  | Overstated: "0.13 dependency weight". `0.12.1` has the same PQ set (`ml-kem`, `hpke`, `p256`, `sha3`) **[V]**; only `0.11.5` lacks it. Measured in a scratch crate, optimized, stripped **[V]**: 130 / 150 / 147 lock entries, 17 / 20 / 22 s cold build, 1.15 MB each (magic's lock: 271 entries). Weight does not decide                                                                                                   |
| C3  | Wrong detail: `secret-service 6` `crypto-rust` also needs `sha2 ^0.11` **[V]**, so a second `sha2` arrives with the keyring anyway. The 0.13 `legacy` gate does not matter: the scrypt API builds with `default-features = false` **[V]**                                                                                                                                                                                    |
| C4  | Gap: three more integrity attacks. Swap (valid ciphertext of file A copied over file B), rollback (old ciphertext restored), downgrade (a plain file dropped into the store while plain files are accepted)                                                                                                                                                                                                                  |
| C5  | Gap: wrong key and a modified header give the same error, `DecryptionFailed`; only payload damage differs **[V]**. A key id outside the file is needed for a useful message                                                                                                                                                                                                                                                  |
| C6  | Gap: the wrapper evals **all** stdout. Q14's `ee cat`, `ee key export` and the output of an `ee exec` child would be executed by the shell                                                                                                                                                                                                                                                                                   |
| C7  | Gap: no protocol version between wrapper and binary. Variant (a) with an old fish wrapper does not fail closed (joined lines are executed). The current `eval "$(…)"` ignores the exit status of magic                                                                                                                                                                                                                       |
| C8  | Gap: `unsafe_code = "forbid"` in the workspace **[V]**; section 2.8 assumes a signal handler, and `sigaction` in `nix` is `unsafe` **[U]**. The release profile has no `panic = "abort"` **[V]**, so `Drop` cleanup runs on panic                                                                                                                                                                                            |
| C9  | Gap: `linux-keyutils 0.2.6` and `age 0.13.0` are both from 2026-12-01 **[V]**, listed as plain versions. macOS `fsync` does not flush the drive cache; `F_FULLFSYNC` does **[U]**                                                                                                                                                                                                                                            |
| C10 | Still **[U]**, re-verify in round 3 on real systems: fish `source`/`$pipestatus`; zsh `$-`; bash 3.2; Keychain ACL after an update; Secret Service when locked or absent; kernel keyring possession over SSH; every `op` flag; `std::process::Command` resets the child's signal mask; `nix` `prctl`/`setrlimit` API                                                                                                         |

## 2. Decisions

Changed 2026-12-08 (requirement: every file encrypted): 2.1 (Q12, Q13), 2.2, 2.3, 2.5, 2.8, 2.9, 2.11, 2.13. All files in the store end up encrypted and open in `ee`; plain files are never silently rewritten; no `plain: allow|deny` policy.

### 2.1 Answers to the 18 questions

| Q          | Decision                                                                                                                                                                      | Reason                                                               |
| ---------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| 1          | `age = "=0.12.1"`, no features; **scrypt recipient only**; no x25519, PQ, armor, plugin                                                                                       | Five months old, patched line, same `sha2`/`rand` majors as our lock |
| 2          | Whole file; content is arbitrary shell text                                                                                                                                   | Only form that hides everything and keeps existing files valid       |
| 3          | Symmetric: file = age scrypt with the master key as passphrase, work factor 10; first plaintext line binds the name                                                           | Authenticated, no own format, `age -d` recovers                      |
| 4          | Variant (a): magic prints the decrypted content, the wrapper evals it; wrapper protocol v2 (`MAGIC_EE_WRAP=2`)                                                                | One process, one unlock, bash 3.2 safe, status visible               |
| 5          | Yes: without `MAGIC_EE_WRAP=2`, or with stdout on a tty, plaintext is never emitted                                                                                           | Fail closed                                                          |
| 6          | One master key per user. Key slot and config in `${XDG_DATA_HOME:-~/.local/share}/magic/ee/`                                                                                  | Dotfile syncs take `~/.config`; the config can name a command        |
| 7          | Chain: env → kernel-keyring cache → OS keyring → `key_cmd` → passphrase slot (2.4)                                                                                            | Most silent first                                                    |
| 8          | `secret-service 6.0.0` direct, feature `keyring` (default on) pulls `tokio`                                                                                                   | Same `zbus 6` as the lock; `keyring 4` adds a second zbus            |
| 9          | Accept one Keychain prompt per updated binary **[U]**; denial falls through to the passphrase                                                                                 | Not testable here; the chain has a fallback                          |
| 10         | No agent. Linux: kernel user keyring, 8 h sliding timeout. macOS: Keychain is the cache. `ee lock` drops the cache                                                            | No daemon to secure or keep alive                                    |
| 11         | Passphrase slot `key.age` is mandatory at `ee key init`; `ee key export`; rotation keeps two keys until done                                                                  | A keyring is not a backup                                            |
| 12         | Explicit `ee migrate`. Plain files are always listed (tag `plain`), never silently rewritten; sourcing one asks "encrypt now?" (2.8)                                          | No silent rewrite of user data; every file ends up encrypted         |
| 13         | `<name>.age`; names stay visible; state files unchanged; discovery lists every non-dot file (`x.age` shown as `x`, plain files tagged `plain`)                                | Hiding names breaks picker and MRU for little gain                   |
| 15         | Preview decrypts on Right, values masked, `v` reveals                                                                                                                         | Screen shares                                                        |
| 17         | Key provider through a generic `key_cmd` (always built); vault sync of ciphertext behind feature `onepassword` (off); service accounts work through the inherited environment | `op` must never be in the source path                                |
| 14, 16, 18 | Sections 2.9, 2.7, 2.12                                                                                                                                                       |                                                                      |

### 2.2 Crypto, format, integrity

Changed 2026-12-08 (requirement: every file encrypted): content limits.

- Master key (MK): 32 random bytes (`getrandom`). Text form: `EEK1` + base32 (RFC 4648, upper case, no padding) of `key ‖ sha256(key)[0..3]` = 60 characters; own encoder, pure. This exact string is the age passphrase.
- Key id: first 8 hex digits of `sha256("magic-ee-keyid-v1\0" ‖ text form)`, kept in `<store>/.ee_keyid` and the config. A hint for messages only (C5), never trusted.
- File: binary age v1, one scrypt stanza, `set_work_factor(10)`, overhead 182 bytes **[V]**. Decrypt with `set_max_work_factor(12)`, so a forged high factor cannot stall the shell.
- Plaintext = `#ee1 <name>\n` + content. After decryption the name must equal the file stem, else "renamed or swapped" (C4). The line is removed before eval, edit and preview; `ee mv` re-encrypts. Rollback is not detected (section 4).
- Limit before encryption: arbitrary bytes (NUL and non-UTF-8 allowed), at most 64 MiB; above → `TooLarge`, a clear error, never a silent skip. Sourcing needs UTF-8 without NUL, else exit 1 "not shell text; use `ee decrypt <name>`". Decryption verifies the whole payload in a `Zeroizing` buffer before one byte goes to stdout.
- Recovery without magic: `age -d key.age` (passphrase) prints the MK; `age -d prod.age`, then paste the MK.

### 2.3 Layout

Changed 2026-12-08 (requirement: every file encrypted): name rule, no `plain` config key.

| Path                                                            | Content                                                                                                                                                                                                                                                                                                                                                                                                  | Mode |
| --------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---- |
| `~/.config/envvars/`                                            | Store, unchanged location                                                                                                                                                                                                                                                                                                                                                                                | 0700 |
| `…/<name>.age`                                                  | Encrypted file. Stored name = any file name: non-empty, ≤255 bytes, no `/`, NUL or newline, not starting with `.`; spaces and reserved words allowed. Display name `x`. Subcommand words (`cli::WORDS`) are refused as `ee new`/`ee mv` targets and reached as `ee use <name>`; `ee <word>` stays the subcommand. With `prod` and `prod.age` both present `.age` wins and a warning names the plain file | 0600 |
| `…/.ee_history`, `.ee_counts`, `.ee_keyid`, `.ee_migrate_asked` | State as today, keyed by display name (stem), so old entries stay valid; key id hint; marker that the one-time "encrypt all" question was declined                                                                                                                                                                                                                                                       | 0600 |
| `…/.<name>.age.<rand>.tmp`                                      | Ciphertext during an atomic write; swept when older than 1 h                                                                                                                                                                                                                                                                                                                                             | 0600 |
| `…/.<name>.lock`                                                | `flock` target for edit, `mv`, `rm`, sync                                                                                                                                                                                                                                                                                                                                                                | 0600 |
| `…/.ee_sync.json`, `…/.trash/`                                  | Feature `onepassword` only                                                                                                                                                                                                                                                                                                                                                                               | 0600 |
| `~/.local/share/magic/ee/config.json`                           | `keyid`, `cache_ttl_min`, `key_cmd`, `op` (parsed with `serde_json`)                                                                                                                                                                                                                                                                                                                                     | 0600 |
| `~/.local/share/magic/ee/key.age`                               | Passphrase slot: age scrypt (work factor 18) of the key list, one text key per line                                                                                                                                                                                                                                                                                                                      | 0600 |

### 2.4 Key hierarchy and unlock

MK encrypts every file. Each slot holds the key list: current first, plus the previous key during a rotation.

| Order | Source                                   | Detail                                                                                                                                                                                                                                             |
| ----- | ---------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1     | `MAGIC_EE_KEY_FILE`, then `MAGIC_EE_KEY` | CI and containers; no slot and no init needed. A wrong key here stops the chain                                                                                                                                                                    |
| 2     | Cache (Linux)                            | `linux-keyutils`, user keyring, key `magic-ee:<keyid>`, timeout refreshed on use; filled after a successful step 4 or 5. Errors (seccomp, no possession) are skipped                                                                               |
| 3     | OS keyring                               | Secret Service item (attributes `application=magic`, `service=ee`, `keyid`); macOS generic password `com.boringdevtools.magic.ee`. 3 s timeout. A locked collection is unlocked through its prompt only when `DISPLAY` or `WAYLAND_DISPLAY` is set |
| 4     | `key_cmd`                                | argv array from the config, no shell; stdout ≤ 4 KiB must parse as `EEK1…`; 60 s timeout. Example: `["op","document","get","<id>","--vault","Private"]`. Also covers `pass`, hardware keys through `age -d`                                        |
| 5     | Passphrase slot                          | Prompt on `/dev/tty` with the existing crossterm reader, no echo, 3 tries; skipped without a tty                                                                                                                                                   |

- Defaults: Linux desktop and macOS = keyring + passphrase slot. SSH, bare tty, WSL = passphrase once per 8 h. macOS over SSH = passphrase each time (accepted). CI = environment.
- `ee key init`: generate MK; ask the recovery passphrase twice (minimum 10 characters); write `key.age`; store in the OS keyring when reachable (`--no-keyring` skips); write config and `.ee_keyid`. `ee new` runs it when no key exists.
- Backup: `key.age` + passphrase, or `ee key export` (text key on `/dev/tty`, alternate screen; `--out <file>` writes 0600). `ee key import` rebuilds the slots from the text key. `ee key passwd` rewrites `key.age` only. `ee key keyring on|off` adds or removes the keyring slot.
- `ee key rotate`: (1) all slots := `[new, old]`; (2) each file: decrypt, encrypt with new, atomic replace; (3) verify that every file opens with new; (4) slots := `[new]`. A crash at any step leaves every file readable; the command is restartable.

### 2.5 Sourcing

On success magic prints exactly the file content; on cancel or failure nothing (stderr explains). bash ≥ 3.2 and zsh, then fish:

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

```fish
function ee
    contains -- "$argv[1]" exec decrypt; and begin; command magic env $argv; return; end
    env MAGIC_EE_WRAP=2 magic env $argv | source
    return $pipestatus[1]
end
```

- Status: magic failed → its code, nothing evaluated; else the status of the evaluated code (fish: the status of magic). Safe under `set -e` and `set -u`. Exit codes: 0 done or cancelled, 1 error, 2 usage, 3 locked, 4 integrity.
- xtrace is off around capture and eval, then restored: values never reach a trace log. No process substitution, here-string or temp file: nothing touches the disk, bash 3.2 needs no special path.
- fish gets a stream, not a checked string: magic emits the verified content with one `write_all`, then exits 0 (section 4).
- Stale wrappers (shells opened before the update) do not set `MAGIC_EE_WRAP`. For an encrypted target magic prints, before any unlock, one line valid in bash, zsh and fish: `echo 'ee: old shell wrapper; open a new shell or run: eval "$(magic init <shell>)"' >&2; false`. With stdout on a tty: hint on stderr, exit 2. Plain files: see 2.8 (prompt, else the `source '<path>'` line).
- `exec` and `decrypt` bypass the eval (C6). Every other subcommand writes only to stderr or `/dev/tty`.

### 2.6 Atomic write, locking, hardening

- Write: `.<name>.age.<rand>.tmp` in the store (`O_EXCL`, 0600) → `write_all` → `fsync` (macOS `F_FULLFSYNC`) → `rename` → `fsync` of the directory. Before it: encrypt, decrypt in memory, compare. State files use the same writer.
- Lock: non-blocking `flock` on `.<name>.lock` for the whole edit session; a second editor gets "being edited". At commit the SHA-256 of the ciphertext read at open is compared with the file on disk; a difference (sync tool, `ee sync`) asks: overwrite / save as `<name>-conflict-<time>` / abort.
- Process: `umask(077)`, `RLIMIT_CORE = 0`, Linux `PR_SET_DUMPABLE = 0` before any unlock. Secrets live in `Zeroizing`/`SecretString`; never in argv, in an `anyhow` message, or in the environment of the editor or `op`.

### 2.7 Edit flow (`ee edit`, `ee new`, `^e`, `^n`)

| Step            | Decision                                                                                                                                                                                                                                     |
| --------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Temp base       | Linux: `$XDG_RUNTIME_DIR` when it is a directory owned by the user with mode 0700; else `/dev/shm`; else refuse unless `--disk-tmp`. macOS: `$TMPDIR` (on disk, per user) with one warning                                                   |
| Temp file       | `tempfile` private dir `magic-ee.XXXXXX` (0700); inside it `<name>` (`O_EXCL`, 0600) and a `pid` file. At every ee start, dirs of this uid with a dead pid are wiped                                                                         |
| Editor          | `$VISUAL`, then `$EDITOR`, then `vi` (order changed to the convention). Run as git does, `sh -c '<editor> "$@"' <editor> <path>`: arguments work without a parser crate. tty on stdin/stdout/stderr                                          |
| Hardening       | Base name `vim` or `nvim`: append `-n -i NONE --cmd 'set nobackup nowritebackup noundofile'` (accepted by vim 9.1 **[V]**). `vi`: nothing (may be nvi). Swap and backup files of other editors land in the private dir and are wiped with it |
| GUI editors     | `code`, `codium`, `subl`, `zed`, `gedit`, `kate`, `mate` without `-w`/`--wait`: refuse with a hint (pure function)                                                                                                                           |
| Signals         | Block INT, QUIT, TERM, HUP before the spawn (the child gets a clean mask **[U]**); a `sigwait` thread handles TERM/HUP: kill the editor, wipe, exit 128+n. INT/QUIT belong to the editor                                                     |
| After exit      | Exit ≠ 0 → abort, nothing saved. Read back **by path** (rename-on-save). Equal to the original → "unchanged", no write                                                                                                                       |
| Validation      | Limits of 2.2, then `bash -n` (else `sh -n`) with the text on stdin, as a warning. On a finding ask on the tty: edit again / save anyway / abort; the temp file lives until the answer                                                       |
| Commit, cleanup | 2.6, then a `Drop` guard overwrites each file in the private dir with zeros, unlinks, removes the dir. It runs on every path except SIGKILL and power loss (start-up wipe covers those)                                                      |

### 2.8 Migration

Changed 2026-12-08 (requirement: every file encrypted): covers every file; no skips for name or encoding; no `plain` policy.

`ee migrate [--dry-run] [--keep-plain]`, needs a key. Covers every regular non-dot file in the store without a `.age` suffix (no name or UTF-8 skips). Phase 1, per plain file: encrypt `x` to `x.age`, verify, original untouched. If `x.age` exists: reuse it when it opens to identical content, else migrate to `x-plain-<unix time>.age` (never overwrite, never skip). Skip reasons are only `Io(String)` and `TooLarge`; any skip blocks phase 2 and exits 1. Phase 2, only after a clean phase 1: overwrite each original with zeros, `fsync`, unlink (`--keep-plain` skips the delete).

- Interactive = `/dev/tty` openable (prompt via `Prompt::choose`). Sourcing a plain file (`ee <name>`, picker Enter): interactive → "encrypt <name> now? [Y/n]"; Y = migrate that one file (same two phases) then source the decrypted content through v2; n = print `source '<path>'` with a warning. Non-interactive → warning + `ee migrate` hint, prints the `source` line.
- On any interactive `ee` run (picker or use) with plain files present and no `.ee_migrate_asked`: ask once "N plain files; encrypt all now? [Y/n]"; Y runs migrate, n writes `.ee_migrate_asked`.

- No plaintext backup: the original is the backup until its ciphertext is verified.
- The overwrite is best effort: SSD wear levelling, CoW filesystems, snapshots, Time Machine, cloud and dotfile sync keep old blocks. The command ends with "these values were stored in clear; rotate them".
- Scripts that `source ~/.config/envvars/x` break. Replacements: `magic env exec x -- cmd`, or `eval "$(MAGIC_EE_WRAP=2 magic env x)"`.

### 2.9 CLI and TUI

Hand-written pure parser `parse(args) -> Command` (ee gets raw args). An unknown first word that is no file name → usage on stderr, exit 2.

| Command                                                                           | Action                                                                                                                                    |
| --------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| `ee`; `ee <name>`; `ee use <name>`                                                | Picker; source without the picker (exact name; `use` for names equal to a subcommand)                                                     |
| `ee new <name> [--from <file>\|-]`                                                | Create through the editor, or import a file or stdin                                                                                      |
| `ee edit [name]`, `ee rm <name>`, `ee mv <a> <b>`, `ee ls`                        | Manage; `ls` prints names with a `plain` tag on stderr, `error: plain file <x> (run ee migrate)` per plain file, exit 1 while any remains |
| `ee show <name> [--reveal]`                                                       | Masked view on `/dev/tty`                                                                                                                 |
| `magic env decrypt <name>`                                                        | Plaintext on stdout; refused when stdout is a tty                                                                                         |
| `magic env exec <name>… -- <cmd>`                                                 | `bash` (else `sh`) evaluates the files, then `exec`s the command. Lowest priority; may move to a later change                             |
| `ee key init\|status\|export\|import\|passwd\|rotate\|keyring on\|off`, `ee lock` | 2.4                                                                                                                                       |
| `ee migrate`; `ee help`                                                           | 2.8; usage on stderr                                                                                                                      |
| `ee sync [--dry-run]`, `ee key store --op`                                        | Feature `onepassword`                                                                                                                     |

- TUI: `plain` tag on plain rows (Enter asks "encrypt now?", 2.8); `^n` new, `^e` edit, `^d` delete with confirm; unlock on the first Enter, Right or `^e` (TUI suspended for the prompt); preview masks the value of `[export ]NAME=…` lines (`v` toggles), other lines are shown.
- `magic doctor`: slots present, key id match, keyring reachable, cache available, plain files left (`Fail`, fix `ee migrate`), files on an old key, stale temp dirs, store and file modes, wrapper version of the calling shell.

### 2.10 1Password

- Key provider, always built: `key_cmd`. Feature `onepassword` (not in `default`; goes into release builds after a test with a real account) adds `ee key store --op` (saves the text key as a Document, default vault `Private`, and sets `key_cmd`) and `ee sync`.
- Sync model: **ciphertext** files as Document items titled `ee/<name>` in a dedicated vault (`op.vault`, default `magic-ee`). 1Password is transport and backup; local files stay the source for `ee`; offline use is unaffected.
- Invocation **[U]**: `op` from `PATH` or `op.bin`; `--account` from the config; `--format json`; data only through stdin/stdout (`op document create -`, `op document edit <id> -`, `op document get <id>`), never argv; 30 s timeout; environment inherited (`OP_SERVICE_ACCOUNT_TOKEN`).
- `ee sync` is explicit only. `.ee_sync.json` keeps `{item id, remote version, local sha256}` per name from the last sync. A remote file that fails decryption or the name check is never installed.

| Local changed | Remote changed | Action                                                                                      |
| ------------- | -------------- | ------------------------------------------------------------------------------------------- |
| yes           | no             | Push (`document edit`) after a fresh version check                                          |
| no            | yes            | Pull to memory, verify with the MK, atomic install                                          |
| yes           | yes            | No merge: remote is installed as `<name>-conflict-<time>` (re-encrypted); the user resolves |
| deleted       | no             | Archive the remote item                                                                     |
| no            | deleted        | Move the local file to `.trash/`                                                            |

### 2.11 Failure modes

| Situation                                                                        | Behaviour                                                                                                         |
| -------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| Keyring absent, locked, timeout, denied; `op` missing or signed out in `key_cmd` | One stderr line, next source in the chain                                                                         |
| No source succeeds                                                               | Exit 3, list of sources tried, nothing on stdout                                                                  |
| Wrong key or forged header                                                       | Exit 4: "cannot decrypt `<name>`: store key id X, your key id Y", or "modified or damaged" when the ids match     |
| Damaged or truncated payload, name mismatch, work factor too high                | Exit 4, nothing evaluated; hint: restore from backup or `ee sync`                                                 |
| Crash or power loss during a write                                               | Old or new file; the leftover `.tmp` is swept                                                                     |
| Crash during edit                                                                | Plaintext stays in the runtime dir until the next ee start, logout or reboot                                      |
| Editor missing, exit ≠ 0, GUI without wait flag                                  | Nothing saved, message with the fix                                                                               |
| Concurrent edit; file changed on disk                                            | Refused by the lock; conflict question (2.6)                                                                      |
| Passphrase lost, keyring works / all slots lost, no export                       | `ee key passwd` after a keyring unlock / data is lost (stated at `ee key init`)                                   |
| `ee sync` without `op`, signed out, timeout                                      | Exit 1, no local change                                                                                           |
| Plain file in the store                                                          | Listed with tag `plain`; sourcing asks "encrypt now?" or warns with the `source` line (2.8); `ee ls`, doctor fail |

### 2.12 Tests

- Pure, unit-tested beside the source: key text form and checksum, key id, name rules, `parse`, file classification, inner line, masking, editor command and flags, GUI detection, temp-base choice, chain order over a `KeySource` trait with fakes, sync table, stale-wrapper line. Crypto: round trip, wrong key, flipped header and payload, truncation, swapped names, high work factor. Keys are visible constants; no real secret, no network.
- `tests/it/main.rs` (one binary, a module per topic): fake `$HOME`/`XDG_*`; `MAGIC_EE_KEY_FILE` as key source; stub editors (append a line, exit 1, rename-on-save, no change); a stub `op` on `PATH` that keeps documents in a directory; a fake keyring behind the trait. Real Secret Service, Keychain and kernel keyring are never touched in CI.
- Wrappers: extend `wrapper_evals_cd` to `ee` with a stub `magic` for bash, zsh, fish (skip a missing shell): multi-line content, quotes, failure status, empty output, no value in xtrace output, stale-wrapper line. Add zsh and fish to CI.
- Crash safety: the atomic writer takes a fail point (after write, fsync, rename) and the test asserts old-or-new content; rotation is interrupted after each step and resumed.
- Leak check: after each integration test, scan the fake home and the temp base for the marker `EE_TEST_PLAINTEXT_MARKER`; it must occur in no file.

### 2.13 Crates, features, modules

Changed 2026-12-08 (requirement: every file encrypted): `store.rs` and `cli.rs` rules.

| Crate                  | Version, features                                                        | Target | Note                                     |
| ---------------------- | ------------------------------------------------------------------------ | ------ | ---------------------------------------- |
| `age`                  | `=0.12.1`, `default-features = false`                                    | all    | Brings `secrecy 0.10.3` (`age::secrecy`) |
| `zeroize`, `getrandom` | `1`, `0.4`                                                               | all    | Both in the lock (1.9.2, 0.4.3)          |
| `tempfile`             | `3`                                                                      | all    | Moves from dev-dependencies              |
| `nix`                  | `0.31`, add `resource`, `process`                                        | unix   | `flock`, `fsync`, `umask` are in `fs`    |
| `linux-keyutils`       | `=0.2.5`                                                                 | Linux  | Only `libc` and `bitflags`               |
| `secret-service`       | `6.0.0`, `default-features = false`, `rt-tokio`, `crypto-rust`, optional | Linux  | Feature `keyring`; two weeks old         |
| `security-framework`   | `3.7`, `default-features = false`, optional                              | macOS  | Feature `keyring`                        |

- Features: `default = ["portal", "keyring"]`; `keyring = ["dep:secret-service", "dep:security-framework", "dep:tokio"]`; `onepassword = []`. `sha2 0.10` (present) serves key id and hashes.
- Modules: `cmd/env.rs` (run, dispatch, picker) and `cmd/env/`: `cli.rs` (parse, `WORDS`: reserved as `new`/`mv` targets, `ee use <word>` reaches them), `key.rs` (MK text form, key id), `crypt.rs` (seal, open over bytes, inner line), `store.rs` (paths, name rule of 2.3, discovery incl. plain entries, atomic write, locks, config without a `plain` policy), `unlock.rs` (`KeySource`, chain, env, `key_cmd`, passphrase), `keyring.rs` (Secret Service, Keychain, kernel cache), `edit.rs` (temp guard, editor, signals, validation), `emit.rs` (wrapper protocol), `migrate.rs`, `exec.rs`, `mask.rs`, `op.rs` (feature).
- Also touched: `cmd/init.rs` (wrappers), `cmd/doctor.rs`, `site/pages/docs.md`; `tui/util.rs::edit_file` stays for other callers.

## 3. Rejected alternatives

| Alternative                                         | Reason                                                                                             |
| --------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| age x25519 or `age::pq` recipients                  | Public recipient = forgeable file = code execution; PQ is unreadable by age CLI 1.1.1              |
| x25519 with a secret recipient; age + detached MAC  | Security by hiding a public key; a second format and key beside an AEAD that already authenticates |
| Direct `chacha20poly1305` + own format              | No outside recovery tool, own format to review, saves only about 20 small crates                   |
| `age 0.13.0` now; `age 0.11.5`                      | One week old, nothing we need (revisit at its first patch release); oldest maintained line         |
| Default scrypt work factor for files                | 0.6 s per source, no gain with a 256-bit key                                                       |
| Per-value encryption, sops, `rops`; per-file keys   | Names in clear, needs a grammar, external binary; no team use case                                 |
| `source <(magic env cat)`; temp file or memfd       | Second process and unlock, lost status, bash 3.2 failure; plaintext file can stay behind           |
| Agent daemon                                        | Lifecycle and socket to secure for a small gain on macOS SSH                                       |
| `keyring 4`; `security` / `secret-tool` CLIs        | Second zbus or libdbus on musl; secret in argv, tool often absent                                  |
| age `plugin` feature, `age-plugin-op`               | `key_cmd` covers hardware and 1Password keys without plugin code                                   |
| `rpassword`, `shlex`, `fd-lock`, `atomicwrites`     | crossterm reader, `sh -c`, `nix` and `tempfile` cover them                                         |
| Plaintext in 1Password; `op://` reference files     | `op` latency and login in the source path; second file format                                      |
| Automatic migration; plaintext backup; hidden names | Silent delete of user data; recreates the leak; picker and sync need names                         |

## 4. Residual risks and unverified points

- Out of scope: same-user malware and root read the keyring (Secret Service has no per-application control), the cache, shell memory and `/proc/<pid>/environ`. Whoever can write `config.json` sets `key_cmd` and runs code at the next unlock; this equals same-user access.
- Rollback to an older valid file by someone with write access to the store is not detected.
- macOS: edit temp files are on disk (`$TMPDIR`), zero overwrite on APFS is best effort, rely on FileVault; Keychain prompts after each update **[U]**; no cache over SSH.
- tmpfs pages and process memory can reach swap or a hibernation image. Editors other than vim/nvim can keep copies elsewhere (undo, local history, cloud sync, plugins, AI assistants). Scrollback can keep revealed values. Documented only.
- fish: a kill of magic inside its single stdout write can source a prefix of the user's own verified file.
- Migration cannot erase old plaintext blocks, snapshots or backups: the user must rotate the values. `MAGIC_EE_KEY` is visible to same-uid processes and environment dumps: prefer `MAGIC_EE_KEY_FILE`.
- Not executed here **[U]**: both wrapper snippets (bash 5.2 is present, but the guard blocks eval tests); `secret-service 6` API and its musl/`cross` build; `security-framework` calls; `linux-keyutils` in containers; the `nix` API for `prctl`, `setrlimit`, `F_FULLFSYNC` and a safe signal mask; all `op` subcommands; size and build time inside magic (measured in a scratch crate only). If `secret-service 6.0.0` fails, build without `keyring`: cache and passphrase still work.
