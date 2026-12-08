# ee secrets, round 1: study

Scope: facts only, no design decision. Round 2 designs, round 3 implements.
Marks: **[V]** verified here (crates.io API, `Cargo.lock`, code, 2026-12-08); **[U]** from memory, not verified
(GitHub was unreachable; zsh/fish are not installed; the guard hook blocks `eval` experiments).

## 1. Current ee

| Topic       | Fact                                                                                                                              | Ref                                   |
| ----------- | --------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------- |
| Storage     | `~/.config/envvars/` (hard-coded, `$HOME` only, no XDG); created with the default umask (0755)                                    | `cmd/env.rs:25,241,248`               |
| Files       | Every regular file in the dir, any name, flat (no subdirs); plain shell text; no parsing, no validation                           | `env.rs:28-43`                        |
| State       | `.ee_history` (MRU names), `.ee_counts` (`name\tcount`) in the same dir; written with `fs::write` (not atomic), errors ignored    | `env.rs:23-24`, `tui/util.rs:118-136` |
| Commands    | None. `run()` ignores its args; `ee --help` opens the picker. Empty dir → stderr message, exit 1                                  | `env.rs:245-253`                      |
| Picker      | Type = filter, Enter = source, Right = preview (plaintext lines on screen), `^e` edit, `^r` report, Esc quit                      | `env.rs:96-225`                       |
| Preview     | `load_file_lines` reads the file as is                                                                                            | `env.rs:49-57`                        |
| Edit        | `$EDITOR`, else `$VISUAL`, else `vi`, on the real file; exit status ignored; no arg split (`EDITOR="code --wait"` fails silently) | `tui/util.rs:155-169`, `env.rs:227`   |
| Stdout      | One line: `source '<path>'` (`sh_quote`, valid for POSIX shells and fish). All else on stderr or `/dev/tty`                       | `env.rs:234-239,257`, `util.rs:172`   |
| TUI         | ratatui on `/dev/tty`; `suspend`/`resume` around the editor                                                                       | `tui/mod.rs:89-128`                   |
| Wrappers    | bash/zsh: `ee() { eval "$(command magic env "$@")"; }`; fish: `function ee; eval (command magic env $argv); end`                  | `cmd/init.rs:14,22`                   |
| Dispatch    | argv0 `ee` or `magic env` (alias `ee`), raw args                                                                                  | `main.rs:27,68,109`                   |
| Not wrapped | stdout is a tty → hint on stderr; the line is still printed                                                                       | `util.rs:178-186`                     |
| Doctor      | Checks that rc files contain `magic init`; knows nothing about ee data                                                            | `cmd/doctor.rs:425-441`               |
| Docs        | "Files are plain `.env` style"; data location table                                                                               | `site/pages/docs.md:44-50,144,155`    |

Tests: unit only, no `tests/it`. `env.rs:262-305` (quote, filter, selection, discovery); `init.rs:37-81` (wrapper
text; `wrapper_evals_cd` runs real bash/zsh with a stub binary, for `eee` only); `util.rs:188-338` (stores, MRU,
`sh_quote`). Nothing covers `edit_file` or the ee eval path.

Consequences for the later rounds:

- The wrapper text comes from `eval "$(magic init zsh)"` in the rc file, so a new wrapper ships with the binary. Shells that are already open keep the old wrapper; new stdout must stay valid for it, or fail closed.
- fish `eval (cmd)` splits the output on newlines and joins it with spaces. This works today because the output is one line. A multi-line payload breaks (a `#` comment eats the rest). **[U]**
- Discovery lists every regular file: key files, lock files, temp files and backups in that dir would show up.
- Preview and the `✓ sourced <name>` message go to the screen; file names and counts stay in clear in the state files.
- Release targets: `x86_64`/`aarch64-unknown-linux-musl` (aarch64 with `cross`), both macOS archs (`.github/workflows/magic-release.yml:29-32`). No Windows. C libraries (libdbus, openssl) are a build problem on musl.
- In `Cargo.lock` now **[V]**: `zbus 6.5.0`, `tokio 1.54.1` (through `ashpd`, feature `portal`, Linux only), `zeroize 1.9.2`, `rustix 1.1.6`, `tempfile 3.27.0` (dev), `nix 0.31.4` (features `signal`, `fs`), `sha2 0.10.9`.

## 2. Options studied

### 2.1 Encryption: `age` crate

`age 0.13.0`, published 2026-12-01 (one week old), MSRV 1.87 (local cargo is 1.97), MIT/Apache, 5.2 M recent downloads **[V]**.

| Topic              | Fact                                                                                                                                                                                                                                                                                   |
| ------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Format             | age v1: text header (one stanza per recipient wraps a 16-byte file key, header MAC), payload = ChaCha20-Poly1305 STREAM in 64 KiB chunks **[U]**                                                                                                                                       |
| Recipients         | x25519 (`age1…`), scrypt passphrase (must be the only recipient), ssh-ed25519/ssh-rsa (feature `ssh`), plugins (feature `plugin`), new in 0.13: `age::pq` (ML-KEM hybrid) and p256 tag types **[V] changelog**                                                                         |
| 0.13 change        | `x25519::Identity::generate` and `x25519::Recipient` are deprecated in favour of `age::pq`; features `legacy` / `legacy-decrypt` gate the non-PQ API, default on now, "expect these to be disabled by default in a future release" **[V]**                                             |
| Interop            | Local `age` CLI is 1.1.1 **[V]**: it cannot read PQ recipients **[U]** (needs age ≥ 1.3). x25519 files are readable by every age/rage/sops/passage version                                                                                                                             |
| Features           | `armor` (PEM-like ASCII), `async`, `cli-common` (pinentry + rpassword prompts), `plugin`, `ssh`; default = `legacy` **[V]**                                                                                                                                                            |
| Dependencies       | Always: `i18n-embed`, `rust-embed`, `nom`, `ml-kem`, `hpke`, `p256`, `sha3`, `scrypt`, `x25519-dalek 3`, `rand 0.10`, `sha2 0.11` (second `sha2` beside our 0.10), `zeroize` **[V]**                                                                                                   |
| Streaming          | `Encryptor::wrap_output` / `Decryptor::decrypt` are `Write`/`Read` adapters; env files are small, in-memory is enough                                                                                                                                                                  |
| Zeroize            | "Best-effort zeroization now covers more of the crate's buffers" (0.13) **[V]**; identities hold secrets in `secrecy` types **[U]**                                                                                                                                                    |
| Encrypted identity | An identity file can itself be an age scrypt file; rage/age prompt for its passphrase **[U]**                                                                                                                                                                                          |
| Plugins            | Runs `age-plugin-<name>` from `PATH` over stdin/stdout. On crates.io **[V]**: `age-plugin-yubikey 0.6.0`, `age-plugin-argon2 0.2.1`, `age-plugin-openpgp-card`, `age-plugin-gpg`; off crates.io **[U]**: `age-plugin-se` (Secure Enclave, Touch ID), `age-plugin-tpm`, `age-plugin-op` |
| No sender auth     | Anyone who knows a public recipient can create a valid file. ee evals the content, so a forged file is code execution. Passphrase (scrypt) mode is symmetric and does not have this problem                                                                                            |
| ssh-agent          | age needs the private key bytes; the ssh-agent protocol only signs. Keys held by an agent (1Password SSH agent included) cannot decrypt **[U]**                                                                                                                                        |

Crypto alternative: `chacha20poly1305 0.11.0` + `argon2 0.6.0` directly **[V] versions**. Smaller dependency tree
and Argon2id instead of scrypt. Costs: an own file format (version, nonce, chunking, multi-recipient key wrap,
rotation), own review burden, and no outside tool for recovery. With age, `age -d -i key file` recovers data
without magic, multi-recipient gives a recovery key for free, and plugins give hardware and 1Password keys for
free. This is why age is the likely base; the open points are the 0.13 dependency weight and the x25519
deprecation (section 4).

### 2.2 sops

Facts **[U]**: file stays YAML/JSON/dotenv/INI; key names in clear, each value `ENC[AES256_GCM,data:…,iv:…,tag:…,type:str]`
with one data key; a `sops` metadata block holds the data key wrapped per recipient (age, PGP, AWS/GCP/Azure KMS,
Vault), `lastmodified` and a MAC over all values. `sops edit` decrypts to a temp file, runs `$EDITOR`, re-encrypts
only if changed. `sops exec-env` runs a child with the variables; `sops exec-file` hands over a FIFO (`--no-fifo` = temp file).

| Shell out to `sops`                                     | Against                                                                                                                                            |
| ------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- |
| Known format, git-diff friendly, KMS backends, team use | Requirement says all content encrypted; sops leaves key names and comments structure in clear (except `binary` type, which is a JSON-wrapped blob) |
| Edit flow already exists                                | dotenv parser: cannot hold arbitrary shell code that current files may contain                                                                     |
|                                                         | External Go binary, version drift, a second config (`.sops.yaml`); "one binary" decision broken                                                    |
|                                                         | No key-unlock UX (keyring, cache); we would build that anyway                                                                                      |

Pure Rust: `rops 0.1.7` (MPL-2.0, last release 2026-02) **[V]**; sops-compatible library, low activity.
Ideas to copy: no rewrite when unchanged; re-open the editor on invalid content; MAC; `exec-env` style child run.

### 2.3 Whole-file vs per-value

| Aspect                  | Whole file (age blob)                    | Per value (sops/dotenvx style)                     |
| ----------------------- | ---------------------------------------- | -------------------------------------------------- |
| "All content encrypted" | Yes                                      | No: key names, order, count, comments visible      |
| Arbitrary shell code    | Kept byte for byte                       | Needs a strict `KEY=VALUE` grammar                 |
| Git diff / merge        | Opaque; whole file changes on each save  | Line-level diff of names; values still change      |
| Implementation          | Small; no parser                         | Parser, quoting rules, MAC over the set            |
| Partial tampering       | Impossible (AEAD over the whole payload) | Needs a MAC, else values can be swapped or removed |
| Preview without unlock  | Nothing (name only)                      | Key names                                          |

### 2.4 Key storage and unlock

`keyring 4.2.0` (2026-08-29, MSRV 1.88) **[V]** is now a thin crate over `keyring-core 1.1.0` plus one store crate
per backend:

| Store crate **[V]**                       | Backend                                              | Build / runtime notes                                                                                                         |
| ----------------------------------------- | ---------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| `apple-native-keyring-store 1.0.3`        | macOS Keychain (`security-framework 3.7`)            | Links system frameworks only. Keychain ACL is tied to the code signature: an unsigned or updated binary prompts again **[U]** |
| `zbus-secret-service-keyring-store 1.0.1` | Secret Service over D-Bus, pure Rust                 | Depends on `secret-service ^5` / `zbus ^5`: a second zbus beside our 6.5.0                                                    |
| `dbus-secret-service-keyring-store 1.1.0` | Secret Service through libdbus (C)                   | Needs libdbus (`vendored` feature builds it); bad fit for musl + `cross`                                                      |
| `linux-keyutils-keyring-store 1.0.0`      | Kernel keyring (`linux-keyutils 0.2.6`, `libc` only) | No daemon; lost at reboot/logout                                                                                              |
| `windows-native-keyring-store`            | Credential Manager                                   | Not a release target                                                                                                          |

- Default feature `v1` = Keychain + Windows + zbus Secret Service. Use `default-features = false` and pick stores.
- Without `keyring`: `secret-service 6.0.0` (2026-11-22, MSRV 1.89, `zbus ^6`, features `rt-tokio`, `crypto-rust` = aes+cbc+hkdf, no openssl) **[V]** matches the zbus already in the lock; `security-framework` for macOS; `linux-keyutils` direct.
- Secret Service at runtime **[U]**: needs a session bus and a provider (gnome-keyring, KWallet, KeePassXC). The login collection is unlocked by PAM at graphical login. Over SSH, in containers, on WSL or a bare tty there is no bus or the collection is locked: the call fails or wants a GUI prompt. No per-application ACL: every process of the user can read every item without a prompt. A file fallback is mandatory.
- Kernel keyring **[U]**: `add_key("user", …)` in the session or user keyring, `keyctl_set_timeout` gives a cache with expiry and no agent process; payload is kernel memory (not swapped); readable by the same uid with possession; often blocked in containers (seccomp).
- An OS keyring is not a backup: a keyring reset (password reset, new machine) loses the key. A recovery path outside the keyring is needed.

| Unlock option                             | Prompts                 | Stolen disk (no FDE)           | Same-user malware     | Headless/SSH         |
| ----------------------------------------- | ----------------------- | ------------------------------ | --------------------- | -------------------- |
| Plain age identity file, 0600             | None                    | Lost                           | Lost                  | Works                |
| Passphrase-wrapped identity + timed cache | Once per cache period   | Safe (scrypt)                  | Lost while cached     | Works (tty prompt)   |
| Identity in OS keyring                    | None after login        | Safe (login password strength) | Lost                  | Fails → fallback     |
| age plugin (yubikey / se / tpm)           | Touch/PIN per decrypt   | Safe                           | Needs presence        | yubikey works        |
| Identity in 1Password (`op read`, plugin) | Biometric, then session | Safe                           | Prompt/ session bound | Service account only |

### 2.5 1Password `op` CLI **[U]** (not installed here)

| Command                                | Use                                                                                                   |
| -------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| `op read 'op://vault/item/field'`      | One secret to stdout: fetch the age identity or a passphrase                                          |
| `op document create/get/edit/delete`   | File as a Document item (`--vault`, title; `create` reads stdin with `-`; `get --out-file` or stdout) |
| `op inject -i tpl`                     | Fills `{{ op://… }}` references in a template                                                         |
| `op run --env-file f -- cmd`           | Resolves `op://` references into the environment of a child only; masks values in its output          |
| `op item list --vault V --format json` | Listing with `updated_at`/`version` for sync decisions                                                |

- Auth: desktop app integration (Touch ID, Windows Hello, Linux polkit/system auth), authorization per terminal session, about 10 min idle and 12 h maximum; or `OP_SERVICE_ACCOUNT_TOKEN` (headless, vault-scoped, rate limited); or manual `op signin`.
- Latency: each call starts a process and talks to the app or the network, roughly 0.3-1.5 s. Too slow per keypress or per file in a list; acceptable once per unlock, with a local cache.
- Secret values must go through stdin/stdout, never argv (`op item edit 'field=value'` shows in `ps`).
- `age-plugin-op`: age plugin that keeps the identity in a 1Password item and calls `op`. With the age `plugin` feature this needs no code in magic.
- 1Password SSH agent keys cannot decrypt age files (section 2.1).
- Sync choices for the bonus: (1) store the age ciphertext as Documents (1Password is transport only, same key problem on the second machine); (2) store plaintext as Documents/Secure Notes (1Password is the encryption; local files are a cache or absent); (3) env file holds only `op://` references. No merge exists: last writer wins unless `version` is compared.

### 2.6 Other tools: ideas to copy

| Tool                         | Model                                                                                                  | Idea worth copying                                                                                  |
| ---------------------------- | ------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------- |
| pass **[U]**                 | One gpg file per secret, git store                                                                     | `pass edit`: temp file in `/dev/shm`, warning when absent; `.gpg-id` = recipients file per dir      |
| passage **[U]**              | pass fork on age; `~/.passage/identities`, `.age-recipients`                                           | Identity may be passphrase-wrapped or a plugin; recipients file separate from identities            |
| gopass **[U]**               | pass-compatible, gpg or age backend, own age agent                                                     | Starts vim with swap/backup/undo/viminfo disabled for the temp file; ramdisk temp; recipient checks |
| fnox `1.52.0` **[V] exists** | `fnox.toml` with per-secret provider (age, KMS, 1Password, keyring …), `fnox exec`, shell hook **[U]** | Provider abstraction; values resolved at use, config can be committed                               |
| dotenvx **[U]**              | `.env` with `encrypted:…` values (ECIES), public key in the file, private key in `.env.keys`           | Anyone can add a secret with the public key only; `dotenvx run -- cmd`                              |
| chamber **[U]**              | AWS SSM Parameter Store + KMS                                                                          | `chamber exec svc -- cmd`: no shell state at all; `export` formats                                  |
| sops                         | Section 2.2                                                                                            | Unchanged → no rewrite; validate → re-edit loop                                                     |

### 2.7 Sourcing without plaintext on disk

Common to all three: after sourcing, values are in the shell's memory and in the environment of every child
(`/proc/<pid>/environ`, readable by the same uid and root). Shell history only records `ee`. With `set -x`, every
executed line of the file is traced to stderr in all variants. bash/zsh behaviour below is standard semantics,
not re-run here.

| Aspect                   | (a) print content, wrapper evals it                                                   | (b) print `source <(magic env cat 'n')`                                          | (c) print `source '<tmp>'; rm` on tmpfs / memfd                               |
| ------------------------ | ------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------- | ----------------------------------------------------------------------------- |
| Plaintext path           | pipe → shell string → `eval`                                                          | pipe → `source` reads `/dev/fd/N`                                                | file in `$XDG_RUNTIME_DIR` or `/dev/shm`                                      |
| On disk                  | No                                                                                    | No (pipe). Never zsh `=(…)`: that form writes a temp file                        | RAM-backed but swappable; macOS has no tmpfs (`$TMPDIR` is on disk)           |
| argv / `ps`              | Nothing (`eval` is a builtin)                                                         | Only the file name                                                               | Only the temp path                                                            |
| xtrace                   | Worst: `+ eval '<whole file>'` in one line, then each line                            | Each line only; emitted code can switch xtrace off around `source`               | Same as (b)                                                                   |
| Left behind on failure   | Nothing. Not wrapped → secrets printed on the terminal (stdout is a tty: must refuse) | Nothing; not wrapped prints a harmless line                                      | File stays if the eval never runs (not wrapped, Ctrl-C, crash); needs a sweep |
| bash                     | All versions                                                                          | bash ≥ 4; macOS `/bin/bash` 3.2 cannot `source` a process substitution **[U]**   | All                                                                           |
| zsh                      | OK                                                                                    | OK                                                                               | OK                                                                            |
| fish                     | `eval (cmd)` breaks multi-line output; needs `cmd \| source` or `string collect`      | `magic env cat 'n' \| source`; `psub` defaults to a temp **file** **[U]**: avoid | OK                                                                            |
| Shell-specific output    | No (if the wrapper handles fish)                                                      | Yes: magic must know the shell (wrapper flag)                                    | No                                                                            |
| Non-export shell code    | Works; `return`, `$0`, `BASH_SOURCE` differ from `source`                             | Same as a real `source`                                                          | Same as a real `source`                                                       |
| Errors                   | magic exit code visible to the wrapper before eval                                    | Exit status of the inner command is lost; second process must unlock again       | Visible                                                                       |
| Old wrapper still loaded | bash/zsh fine; fish breaks on multi-line                                              | bash/zsh fine; fish fine (one line)                                              | Fine                                                                          |

- memfd: a child cannot hand a file descriptor to its parent shell; `/proc/<magic pid>/fd/N` dies with magic. So memfd cannot serve the "print a path, parent sources it" flow. It can serve a child (`ee exec -- cmd`).
- Variant (a'): parse `KEY=VALUE` and print re-quoted `export K='v'` lines. Gives injection safety, `unset` on switch and value masking, but drops arbitrary shell code.
- A zero-shell-state alternative exists in every tool above: `ee exec <file> -- cmd` (environment of one child).

### 2.8 Editing: temp file handling

| Concern           | Facts and practice                                                                                                                                                                                                                    |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Location          | Linux: `$XDG_RUNTIME_DIR` (0700, user-owned, tmpfs under systemd, removed at logout), else `/dev/shm` (world-writable sticky tmpfs), else `$TMPDIR`. tmpfs pages can swap. macOS: only `$TMPDIR` (per-user `/var/folders/…`, on disk) |
| Creation          | Private dir `mkdtemp` 0700, file `O_CREAT\|O_EXCL` 0600, keep the original file name for syntax detection. `tempfile` does this (`Builder`, `tempdir_in`)                                                                             |
| Write-back        | Encrypt to a temp file in the **target** dir → `fsync` → `rename` → `fsync` dir. `tempfile::NamedTempFile::persist` renames but does not sync. No rewrite when unchanged                                                              |
| Validation        | Encrypt, then decrypt and compare before the rename; on failure keep the plaintext session and re-open the editor (sops, visudo)                                                                                                      |
| Concurrency       | Two edits of one file: lock (`flock`, in `nix` `fs`) or compare a hash of the ciphertext before the rename                                                                                                                            |
| Cleanup           | Overwrite + unlink in `Drop`; SIGINT/SIGTERM/SIGHUP handler (`nix` `signal` is present); the editor shares the tty, so Ctrl-C reaches magic too. SIGKILL/power loss: sweep stale dirs at the next start; tmpfs is gone after reboot   |
| Editor leaks      | vim/nvim: swap, backup, `undofile` (persistent undo in `~/.local/state/nvim/undo`), viminfo/shada registers; emacs: `file~`, `#file#`; VS Code: hot-exit backups, local history, settings sync; any editor: clipboard managers        |
| Mitigation        | For `vi`/`vim`/`nvim`: `-n -i NONE --cmd 'set nobackup nowritebackup noundofile'` (gopass, `redact_pass.vim` do this **[U]**); others: document only                                                                                  |
| Rename-on-save    | Editors that save by rename replace the inode: read back by path, not by the open descriptor; a memfd path is therefore unreliable for editors                                                                                        |
| `$EDITOR` parsing | Current code does not split arguments and ignores the exit status (`util.rs:155-169`); a non-zero exit must abort the save                                                                                                            |

### 2.9 Hygiene crates

| Crate **[V] versions**                | Use                                                                                    | Note                                                                                                                        |
| ------------------------------------- | -------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| `zeroize 1.9.2`                       | Wipe buffers on drop (`Zeroizing<Vec<u8>>`)                                            | Already in the lock (transitive)                                                                                            |
| `secrecy 0.10.3`                      | `SecretString`/`SecretBox`: wipe on drop, redacted `Debug`, explicit `expose_secret()` | Last release 2024-10; tiny; age uses it **[U]**                                                                             |
| `tempfile 3.27.0`                     | Private temp dirs/files, `persist` (rename)                                            | Dev-dependency today                                                                                                        |
| `memfd 0.6.6`                         | `memfd_create` + seals (Linux)                                                         | Depends on `rustix ^1`; only for child-process handover                                                                     |
| `rustix 1.1.6`                        | `memfd_create`, `fsync`, `renameat2(RENAME_NOREPLACE)`, `mlock`, `O_TMPFILE`           | In the lock; `nix 0.31` (direct dep) covers `flock`, `fsync`, `umask`, signals; memfd/mlock need its `mman` feature **[U]** |
| `rpassword 7.5.5`                     | Passphrase prompt on the tty without echo                                              | Or the existing TUI on `/dev/tty`                                                                                           |
| `fd-lock 4.0.4`, `atomicwrites 0.4.4` | File lock; atomic replace                                                              | Both small and old (2025-03, 2024-09); `nix` + `tempfile` cover them                                                        |

Process hardening without a crate: `setrlimit(RLIMIT_CORE, 0)` and Linux `prctl(PR_SET_DUMPABLE, 0)` (no core
dump, no same-uid ptrace or `/proc/<pid>/mem`); never put secrets in argv or in the environment of spawned tools;
no secrets in `anyhow` error chains or `Debug` output.

## 3. Threat model

Assets: (A1) secret values in env files; (A2) the key material that unlocks them; (A3) metadata: file names,
variable names, usage history; (A4) integrity of files, because ee executes their content in the user's shell.

| Attacker                                                                                                              | Today                                        | Target state                                                                                   | Scope                                           |
| --------------------------------------------------------------------------------------------------------------------- | -------------------------------------------- | ---------------------------------------------------------------------------------------------- | ----------------------------------------------- |
| Stolen/lost disk, discarded SSD, no FDE                                                                               | Full read                                    | A1 safe if A2 is not in clear on the same disk (keyring, passphrase, hardware, 1Password)      | In                                              |
| Backups, dotfiles repo, cloud sync, `rsync` of `~/.config`                                                            | Full read                                    | A1 safe; A2 must live outside the synced tree or be wrapped; A3 file names leak unless hidden  | In                                              |
| Other local users                                                                                                     | Read if dir/files are world-readable (umask) | Ciphertext only; dir 0700, files 0600, temp files private                                      | In                                              |
| Tampering by someone with write access to the store (sync peer, repo)                                                 | Code execution at next `ee`                  | Detect: recipient-only age files are forgeable (2.1); needs authentication or symmetric mode   | In (round 2 decides)                            |
| Plaintext remnants: editor swap/undo, temp files after a crash, old plain files after migration, filesystem snapshots | n/a                                          | Minimised (2.8); migration cannot erase old blocks/snapshots/backups → tell the user to rotate | In, best effort                                 |
| Shoulder surfing, screen share, scrollback                                                                            | Preview shows values                         | Mask values in preview by default; never print values to stdout on a tty or to stderr          | In                                              |
| `ps` / argv / shell history / xtrace logs                                                                             | Path only                                    | No secret in argv, history or the eval string (2.7)                                            | In                                              |
| Core dumps, swap, hibernation image                                                                                   | n/a                                          | No core dumps of magic; swap is out of our control (recommend encrypted swap)                  | Partly                                          |
| Same-user malware, malicious child process, root                                                                      | Full read                                    | Can read the unlocked keyring, the cache, `/proc/<shell>/environ`, ptrace the shell            | Out (only hardware-presence keys raise the bar) |
| Exported variables in the shell and its children                                                                      | Inherent                                     | Inherent to "source into the shell"; `ee exec` narrows it                                      | Out                                             |
| Clipboard, terminal multiplexer logs, editor plugins, AI assistants reading the buffer                                | Inherent                                     | Document                                                                                       | Out                                             |
| Lost key                                                                                                              | n/a                                          | Recovery recipient / exported backup; without one the data is gone                             | In                                              |
| Crash or power loss during a write                                                                                    | Truncated state files possible               | Old or new ciphertext, never partial (2.8)                                                     | In                                              |

## 4. Open questions for round 2

1. age version and recipient type: 0.13 with deprecated x25519 (`legacy`, readable by every age CLI) or `age::pq` (not readable by age 1.1.1)? Pin 0.13 one week after release, or an older line? Accept the dependency weight (`i18n-embed`, `rust-embed`, PQ crates) in a "small tools" binary; measure binary size and build time.
2. Whole-file is the only form that meets "all content encrypted" and keeps arbitrary shell code. Confirm, or restrict files to `KEY=VALUE` (enables (a'), masking, `unset`)? What do existing user files contain?
3. Integrity (A4): symmetric file key, a MAC/signature beside age, or accept forgeable files with a secret recipient?
4. Sourcing: (a) vs (b). If (b): how does the wrapper tell magic the shell (`--shell`), what is the bash 3.2 path, how are unlock prompts and errors handled in the second process, is xtrace suppressed? Compatibility with old wrappers in open shells, fish in particular.
5. Refuse to print anything secret when stdout is a tty (today only a warning).
6. Key hierarchy: one identity per user for all files, or per file/dir recipients file (passage style)? Where: `~/.config/magic/…`, outside `~/.config/envvars` so a dotfiles sync does not take it along?
7. Default unlock chain and its order: keyring → kernel-keyring cache → passphrase-wrapped identity → plain identity file → plugin. What is the default for a new user with no setup, on Linux desktop, Linux SSH, macOS?
8. Linux Secret Service: `secret-service 6` direct (matches zbus 6 in the lock) or `keyring 4` (second zbus)? It needs tokio/zbus, which today are optional (`portal` feature): make them unconditional on Linux?
9. macOS Keychain with an unsigned, self-updating binary: does each `magic update` re-prompt? Needs a real Mac.
10. Cache/agent: kernel keyring with timeout (no daemon; Linux only) vs a small agent process; macOS answer; default timeout; `ee lock`.
11. Recovery: mandatory second recipient at `ee key init`? Export format (`ee key export`, printable), rotation (`ee key rotate` re-encrypts all files atomically), behaviour when a file cannot be decrypted.
12. Migration: automatic on first run or explicit `ee migrate`? Detect by the age header. Plain and encrypted files side by side during transition? Scripts that `source ~/.config/envvars/x` directly will break.
13. File naming: keep names (ciphertext under the old name) or add `.age`? Hide names (A3) or accept the leak? State files (`.ee_history`, `.ee_counts`) and discovery filter for key, lock and temp files.
14. Command surface: `ee` (picker), `ee <name>`, `ee new`, `ee edit`, `ee cat`, `ee exec`, `ee rm`, `ee mv`, `ee key …`, `ee migrate`, `ee lock`; arg parsing where `run()` ignores args today; `magic doctor` checks.
15. Preview: decrypt on Right (unlock prompt inside the TUI) and mask values by default?
16. Editor: temp location on macOS, vim hardening flags, `$VISUAL`/`$EDITOR` order and argument splitting, GUI editors that return at once (`code` without `--wait`).
17. 1Password: support only through `age-plugin-op`/`op read` for the identity (cheap), or also vault sync of files (which model of 2.5, conflict rule, offline behaviour)? Service accounts in scope?
18. Tests: `tests/it` with a fake `$HOME`, a stub editor, real bash/zsh/fish eval of the wrapper output (fish and zsh are missing in this container and in CI?), crash-injection for the atomic write, and a "no plaintext on disk" check that scans the temp dirs after each test.
