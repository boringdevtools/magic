# ee secrets, round 3: implementation plan

Input: `ee-secrets-2-eval.md` (decisions, authoritative; "2.x" below points into it). Execute task by task.

Changed 2026-12-08 (requirement: every file encrypted): every file in the store ends up encrypted and opens in `ee`; plain files are never silently rewritten. Touches T2, T3, T4, T7, T10, T12, T14. The `plain: allow|deny` policy is gone.

**Goal:** `ee` keeps env files encrypted at rest (`<name>.age`); every file in the store ends up encrypted (plain ones are listed, tagged and migrated on request); a CLI creates, edits, migrates, backs up and rotates them; sourcing stays one command.

**Architecture:** one 32-byte master key (MK, text form `EEK1…`) is the age scrypt passphrase of every file. An unlock chain finds it: environment → kernel-keyring cache → OS keyring → `key_cmd` → passphrase slot `key.age`. `magic env` prints the verified plaintext only to a v2 shell wrapper (`MAGIC_EE_WRAP=2`), which evals it. Every write is atomic and locked. Pure logic sits in small modules under `crates/magic/src/cmd/env/` behind traits with fakes.

**Crates (exact, 2.13):** `age = { version = "=0.12.1", default-features = false }`; `zeroize = "1"`; `getrandom = "0.4"`; `tempfile = "3"` (moves to dependencies); unix `nix = { version = "0.31", features = ["signal", "fs", "resource", "process"] }`; Linux `linux-keyutils = "=0.2.5"`, `secret-service = { version = "6.0.0", default-features = false, features = ["rt-tokio", "crypto-rust"], optional = true }`, `tokio` features `["rt", "time"]`; macOS `security-framework = { version = "3.7", default-features = false, optional = true }`. Features: `default = ["portal", "keyring"]`, `keyring = ["dep:secret-service", "dep:security-framework", "dep:tokio"]`, `onepassword = []`.

## Common rules

- Test: `cargo test -p magic <filter>` (unit tests beside the source in `#[cfg(test)] mod tests`; integration tests in the one binary `crates/magic/tests/it/main.rs`, a `mod` per topic). Before each commit: `cargo fmt -p magic`, `cargo clippy -p magic --all-targets -- -D warnings`, `pnpm run ci`. Locally set `npm_config_manage_package_manager_versions=false` when pnpm fails with "Exec format error".
- Each step pair is: write the test → run → it fails for the stated reason → implement → run → pass. Commit once per task with the given message plus the attribution lines of the session. No version bump, no tag, no push to the default branch.
- `unsafe_code = "forbid"`: use the safe `nix` wrappers named below. No new crate beyond the list above. Only T1 edits `Cargo.toml`.
- Test secrets are visible constants. Test key: bytes `[7u8; 32]` = `EEK1A4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DUXMDP`, key id `f2766e98` (computed with Python for this plan). Marker for leak checks: `EE_TEST_PLAINTEXT_MARKER`.
- Secrets live in `Zeroizing<…>` or `age::secrecy::SecretString`; never in argv, in an `anyhow`/`Display` text, in a child's environment, or in a `Debug` impl (no `derive(Debug)` on key types).
- T1 creates every module as a stub and T7 wires the dispatch, so later tasks edit only their own files.

## Tasks

| Id  | Title                                                             | Depends  | Group | Files (under `crates/magic/` unless a path starts elsewhere)                   |
| --- | ----------------------------------------------------------------- | -------- | ----- | ------------------------------------------------------------------------------ |
| T0  | Spike: verify the unverified                                      | –        | –     | `docs/plans/ee-secrets-4-spike.md`                                             |
| T1  | Dependencies, module skeleton, key text form                      | T0       | –     | `Cargo.toml`, `.cargo/config.toml`, `Cargo.lock`, licenses, `src/cmd/env/*.rs` |
| T2  | Crypto and file format                                            | T1       | A     | `src/cmd/env/crypt.rs`                                                         |
| T3  | Store: names, discovery, config, atomic write, locks              | T1       | A     | `src/cmd/env/store.rs`                                                         |
| T4  | CLI parser and wrapper protocol                                   | T1       | A     | `src/cmd/env/cli.rs`, `src/cmd/env/emit.rs`                                    |
| T5  | Unlock chain, env / `key_cmd` / passphrase sources, hardening     | T2, T3   | –     | `src/cmd/env/unlock.rs`                                                        |
| T6  | Kernel-keyring cache and OS keyring                               | T5       | B     | `src/cmd/env/keyring.rs`                                                       |
| T7  | Sourcing path, dispatch, wrapper v2, stale wrapper                | T4, T5   | B     | `src/cmd/env.rs`, `src/cmd/init.rs`, `tests/it/*`                              |
| T8  | Key commands: init, status, export, import, passwd, keyring, lock | T6, T7   | –     | `src/cmd/env/keycmd.rs`, `tests/it/key.rs`                                     |
| T9  | `ee new`, `ee edit`, `rm`, `mv` with safe temp files              | T8       | C     | `src/cmd/env/edit.rs`, `src/cmd/env/manage.rs`, `tests/it/edit.rs`             |
| T10 | Migration of plain files                                          | T8       | C     | `src/cmd/env/migrate.rs`, `tests/it/migrate.rs`                                |
| T11 | Key rotation                                                      | T8       | C     | `src/cmd/env/rotate.rs`, `tests/it/rotate.rs`                                  |
| T12 | TUI: tags, `^n ^e ^d`, unlock on demand, masked preview           | T9       | D     | `src/cmd/env.rs`, `src/cmd/env/mask.rs`                                        |
| T13 | `magic env exec`                                                  | T7       | D     | `src/cmd/env/exec.rs`, `tests/it/exec.rs`                                      |
| T14 | `magic doctor` checks                                             | T8       | D     | `src/cmd/doctor.rs`, `src/cmd/env/diag.rs`                                     |
| T15 | Feature `onepassword`: `op` runner, `ee key store --op`           | T8       | E     | `src/cmd/env/op.rs`, `tests/it/op.rs`, `tests/it/bin/op`                       |
| T16 | Feature `onepassword`: `ee sync`                                  | T15, T9  | –     | `src/cmd/env/op.rs`, `src/cmd/env/sync.rs`, `tests/it/op.rs`                   |
| T17 | Docs: site, project notes, crate notes                            | T14, T16 | F     | `site/pages/docs.md`, `docs/agents/project.md`, `crates/magic/AGENTS.md`       |
| T18 | End-to-end test, leak checks, zsh and fish in CI                  | T16      | F     | `tests/it/e2e.rs`, `tests/it/main.rs`, `scripts/ci-extra.sh`                   |

Tasks with the same group letter can run in parallel (at most 3 agents). T15 (group E) can also run beside group D.

### T0. Spike: verify the unverified

No repo code. Work in a scratch crate outside the repo (`cargo new` in a temp dir, same pins); record each result in `docs/plans/ee-secrets-4-spike.md` as a table `item | result | evidence | change to this plan`. The guard hook blocks ad-hoc scripts that eval command output: run shell snippets from a Rust `#[test]` with `Command::new(sh).args(["-c", code])`, as `init.rs::wrapper_evals_cd` does.

| Id  | Check                                                                                                                                                                                                                                                   | Pass condition                                               |
| --- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------ |
| S1  | bash wrapper of 2.5 with a stub `magic` (prints 3 lines: an `export A='x y'`, a `# comment`, `export B="q'q"`); again with stub exit 3; with empty output; under `set -eu`; under `set -x` with stderr captured                                         | A and B set; status 3 and nothing set; no value in the trace |
| S2  | The same for zsh and fish (2.5 fish function; `$pipestatus[1]`, `source` from a pipe). Install with the system package manager; when that is impossible, mark **[U]** and keep the tests of T7 skipping                                                 | as S1                                                        |
| S3  | Stale line `echo '…' >&2; false` through the **old** wrappers (`eval "$(…)"`, fish `eval (…)`)                                                                                                                                                          | message on stderr, nothing set                               |
| S4  | `age 0.12.1`: `scrypt::Recipient::new(SecretString)` + `set_work_factor(10)`, `Encryptor::with_recipients`, `wrap_output`; `Decryptor::new`, `scrypt::Identity::new` + `set_max_work_factor(12)`; error variants for wrong key, factor 18, flipped byte | compiles without default features; variants written down     |
| S5  | `linux-keyutils 0.2.5`: user keyring, add, search, read, `set_timeout`, `invalidate`; behaviour in a container                                                                                                                                          | calls and error kinds written down                           |
| S6  | `secret-service 6.0.0`: connect, default collection, `is_locked`, search by attributes, create, delete, with `rt-tokio` + `crypto-rust`; `cargo check --target x86_64-unknown-linux-musl`                                                               | compiles; else decide "release builds without `keyring`"     |
| S7  | `nix 0.31`: `sys::stat::umask`, `sys::resource::setrlimit(RLIMIT_CORE, 0, 0)`, `sys::prctl::set_dumpable(false)`, `SigSet::thread_block`, `SigSet::wait`, `fcntl::Flock`, `sys::signal::kill(pid, None)` all without `unsafe`                           | compiles under `#![forbid(unsafe_code)]`                     |
| S8  | A child of `std::process::Command` started while INT/TERM are blocked has an empty mask (`grep SigBlk /proc/self/status` in the child); std `File::sync_all` uses `F_FULLFSYNC` on Apple targets (read the std source)                                  | mask is zero; source line quoted                             |
| S9  | `security-framework 3.7` generic password calls: `cargo check --target aarch64-apple-darwin` when the target is installed, else **[U]**                                                                                                                 | compiles or **[U]**                                          |

- A failed item changes the matching task: write the replacement API or decision into the spike note; later tasks read the note first. `op` flags and Keychain prompts stay **[U]** (no account, no macOS).
- Commit: `docs: ee secrets spike results`. Acceptance: every row S1-S9 has a result and evidence; no file outside `docs/plans/` changed.

### T1. Dependencies, module skeleton, key text form

Files: modify `crates/magic/Cargo.toml` (the list in the header), `Cargo.lock`, `THIRD_PARTY_LICENSES.md` + `third-party-licenses.json` (`node scripts/licenses.mjs`); create `.cargo/config.toml` with the `opt-level = 3` override for `scrypt`, `salsa20`, `pbkdf2`, `sha2` from the spike note (S4: work factor 18 takes ~20 s in a debug test build; the root `Cargo.toml` is template-owned). Create `src/cmd/env/{cli,key,crypt,store,unlock,keyring,emit,keycmd,edit,manage,migrate,rotate,mask,exec,diag}.rs` and, behind `#[cfg(feature = "onepassword")]`, `op.rs`, `sync.rs`; declare them in `src/cmd/env.rs` (`mod cli;` …). Stubs hold one doc comment each.

1. Tests in `key.rs` (fail: `MasterKey` missing):
   - `text_form_vector`: `MasterKey::from_bytes([7; 32]).to_text().expose_secret()` equals the test key; length 60.
   - `parse_round_trip`; `parse_rejects`: wrong prefix → `KeyError::Prefix`; 59 characters → `Length`; a lower-case letter or `1` → `Alphabet`; last character changed → `Checksum`; surrounding whitespace and one trailing newline are accepted.
   - `key_id_vector`: `id()` = `f2766e98`. `generate_differs`: two `generate()` calls differ.
2. Implement: `pub struct MasterKey(Zeroizing<[u8; 32]>)` with `generate() -> io::Result<Self>` (`getrandom::fill`), `from_bytes`, `to_text() -> SecretString`, `parse(&str) -> Result<Self, KeyError>`, `id() -> String`, `ct_eq(&self, &Self) -> bool`. Own RFC 4648 base32 (upper case, no padding) over `key ‖ sha256(key)[0..3]` (35 bytes → 56 characters). Key id = first 8 hex digits of `sha256("magic-ee-keyid-v1\0" ‖ text)`. `pub fn parse_list(text) -> Result<Vec<MasterKey>, KeyError>` (one key per line) and `format_list`.
3. Run `cargo test -p magic key::` → pass; `cargo build -p magic` and `cargo build -p magic --no-default-features` → both build.

Commit: `feat: ee master key text form and module skeleton`. Acceptance: vectors pass; both feature sets build; licenses regenerated; `ee` behaves as before.

### T2. Crypto and file format

Changed 2026-12-08 (requirement: every file encrypted): content is arbitrary bytes; `NotUtf8`/`Nul` removed.

Files: `src/cmd/env/crypt.rs` (tests inside).

1. Tests (fail: functions missing). `K` = test key, `K2` = bytes `[9; 32]`.
   - `round_trip`: `open("prod", &seal("prod", b"export A=1\n", &K)?, &[K])` = `(b"export A=1\n", 0)`; the sealed bytes start with `age-encryption.org/v1\n-> scrypt ` and the stanza line ends with ` 10`.
   - `second_key_opens`: sealed with `K`, opened with `[K2, K]` → index 1. `wrong_key`: `[K2]` → `CryptError::Decrypt`.
   - `flipped_header` (byte 40) → `Decrypt`; `flipped_payload` (last byte) → `Damaged`; `truncated` (len − 10) → `Damaged`; `empty_input` → `Damaged`.
   - `swapped_name`: sealed as `prod`, opened as `staging` → `Name { found: "prod" }`. `no_inner_line`: an age file of `export A=1` made with the raw age API → `NoInnerLine`.
   - `high_work_factor`: a file made with work factor 18 → `WorkFactor`, in under 100 ms.
   - `binary_round_trip`: content with NUL and invalid UTF-8 survives `seal`/`open` byte for byte. `limits`: 64 MiB + 1 → `TooLarge` (a clear error, never a silent skip). `empty_content_ok`.
   - `slot_round_trip`: `open_slot(&seal_slot(&[K, K2], &pass)?, &pass)` returns both keys in order; wrong passphrase → `Decrypt`.
2. Implement (API names per spike S4):

   ```rust
   pub enum CryptError { TooLarge, Decrypt, Damaged, WorkFactor, NoInnerLine, Name { found: String } }
   pub const MAX_LEN: usize = 64 << 20;
   pub fn seal(name: &str, content: &[u8], key: &MasterKey) -> Result<Vec<u8>, CryptError>;
   pub fn open(name: &str, file: &[u8], keys: &[MasterKey]) -> Result<(Zeroizing<Vec<u8>>, usize), CryptError>;
   pub fn seal_slot(keys: &[MasterKey], pass: &SecretString) -> Result<Vec<u8>, CryptError>; // work factor 18
   pub fn open_slot(file: &[u8], pass: &SecretString) -> Result<Vec<MasterKey>, CryptError>; // max factor 20
   ```

   `seal`: plaintext = `#ee1 <name>\n` + content; `scrypt::Recipient::new(key.to_text())`, `set_work_factor(10)`; then decrypt the result in memory and compare before returning (2.6). `open`: per key `scrypt::Identity` with `set_max_work_factor(12)`; read the **whole** payload into a `Zeroizing<Vec<u8>>` before any return; an I/O error while reading the payload → `Damaged`; strip and check the first line. One `Decryptor` per key (age stops at the first stanza error); map errors by the S4 table: `DecryptionFailed` → next key, else `Decrypt`; `ExcessiveWork` → `WorkFactor`; any other `DecryptError` or a payload read error → `Damaged`. `Display` texts name no content.

3. No automatic check against the `age` binary: age 1.1.1 reads a passphrase only from a tty. `age -d` recovery is a manual check in T17.

Commit: `feat: ee file encryption with age scrypt`. Acceptance: all cases pass; no plaintext type without `Zeroizing`.

### T3. Store: names, discovery, config, atomic write, locks

Changed 2026-12-08 (requirement: every file encrypted): any file name is stored; no `Plain` policy.

Files: `src/cmd/env/store.rs` (tests inside, temp dirs from `tempfile`).

1. Tests (fail: items missing):
   - `valid_name`: a stored name is any file name that is non-empty, ≤255 bytes, has no `/`, NUL or newline, and does not start with `.`. Accepts `prod`, `a.b-c_d`, `a b`, 255 bytes, `ls` (reserved words allowed); rejects empty, `.hidden`, 256 bytes, `a/b`, `a\nb`, NUL. `new_target_name`: each word of `cli::WORDS` is refused as an `ee new`/`ee mv` target.
   - `classify`: input `["prod.age", "prod", "dev.env", ".ee_history", ".prod.age.1f.tmp", ".prod.lock", "bad name"]` → entries `bad name` (plain), `dev.env` (plain), `prod` (age); only dot files, tmp, lock and state files are skipped; the warning names the shadowed plain `prod`. Display name: `x.age` → `x`; plain → full file name.
   - `config_round_trip`; `config_missing` → default (`cache_ttl_min` 480); `config_unknown_field_kept_out`; a `key_cmd` that is not an array of strings → error.
   - `atomic_write_modes`: file mode 0600, dir fsynced, no `.tmp` left, content equal. `atomic_write_fail_points`: for each of `AfterWrite`, `AfterSync`, `AfterRename` the target holds the old **or** the new content, never a mix or an empty file.
   - `sweep_removes_old_tmp`: a `.x.age.ab.tmp` with mtime −2 h is removed, one with mtime now stays.
   - `lock_is_exclusive`: second `lock(dir, "prod")` → `LockError::Busy`; after drop it succeeds. `ensure_store_mode`: a 0755 dir becomes 0700.
2. Implement:

   ```rust
   pub struct Paths { pub store: PathBuf, pub data: PathBuf } // ~/.config/envvars, ${XDG_DATA_HOME:-~/.local/share}/magic/ee
   pub enum Kind { Age, Plain }
   pub struct Entry { pub name: String, pub kind: Kind }
   pub struct Config { pub keyid: Option<String>, pub cache_ttl_min: u32, pub key_cmd: Option<Vec<String>>, pub op: Option<serde_json::Value> }
   pub enum FailPoint { None, AfterWrite, AfterSync, AfterRename }
   pub fn atomic_write(dir: &Path, file: &str, bytes: &[u8], fail: FailPoint) -> io::Result<()>;
   pub struct Lock(/* nix::fcntl::Flock<File> */);
   ```

   ```rust
   let tmp = dir.join(format!(".{file}.{:016x}.tmp", rand_u64())); // getrandom
   let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
   let r = (|| { f.write_all(bytes)?; f.sync_all()?; fs::rename(&tmp, dir.join(file))?; File::open(dir)?.sync_all() })();
   if r.is_err() { let _ = fs::remove_file(&tmp); }
   ```

   `sync_all` is the full flush on macOS (S8). A fail point returns an error at its place **without** the cleanup, to imitate a crash. Lock: `Flock::lock(file, FlockArg::LockExclusiveNonblock)` on `.<name>.lock` (0600). `write_state(dir, file, text)` = `atomic_write` for `.ee_history`, `.ee_counts`, `.ee_keyid`, `.ee_migrate_asked`, `config.json`.

Commit: `feat: ee store with atomic writes and locks`. Acceptance: cases pass; no function reads a file body except the config.

### T4. CLI parser and wrapper protocol

Changed 2026-12-08 (requirement: every file encrypted): any stored name is a valid `Use`; reserved words via `ee use`.

Files: `src/cmd/env/cli.rs`, `src/cmd/env/emit.rs` (tests inside).

1. Tests `cli` (fail: `parse` missing), table-driven `parse(&[..]) == Ok(Command::…)`:
   - `[]` → `Pick`; `["prod"]` → `Use("prod")`; `["use", "new"]` → `Use("new")`; `["new", "x"]` → `New { name, from: None }`; `["new", "x", "--from", "-"]` → `from: Some(Stdin)`; `["edit"]` → `Edit(None)`; `["rm", "x"]`, `["mv", "a", "b"]`, `["ls"]`, `["show", "x", "--reveal"]`, `["decrypt", "x"]`, `["exec", "a", "b", "--", "env"]` → `Exec { names: [a, b], cmd: [env] }`; `["key", "init", "--no-keyring", "--passphrase-stdin"]`, `["key", "keyring", "off"]`, `["key", "export", "--out", "f"]`, `["key", "rotate"]`, `["lock"]`, `["migrate", "--dry-run", "--keep-plain"]`, `["help"]`, `["--help"]` → `Help`; `["sync", "--dry-run"]`, `["key", "store", "--op"]`.
   - Errors → `Err(Usage(_))`: `["new"]`, `["mv", "a"]`, `["exec", "a"]` (no `--`), `["key", "bogus"]`, `["new", "ls"]` and `["mv", "a", "ls"]` (reserved word as target), `["new", ".x"]` (invalid name). Not errors: `["bad name"]` → `Use("bad name")`, `["use", "ls"]` → `Use("ls")`; `["ls"]` stays the subcommand.
2. Tests `emit`:
   - `wrap_state`: `(Some("2"), false)` → `V2`; `(None, false)` and `(Some("1"), false)` → `Stale`; `(_, true)` → `Tty`.
   - `stale_line_is_one_line_and_fails`: no newline inside, ends with `; false`, contains no `$(` outside single quotes.
   - `emit_once`: a writer that counts calls sees exactly one `write` for a 100 KiB body. `exit_codes`: `Ok=0, Error=1, Usage=2, Locked=3, Integrity=4`; `CryptError::Decrypt|Damaged|Name|WorkFactor|NoInnerLine` → `Integrity`.
3. Implement: `pub const WORDS: &[&str]` (all subcommand words); `pub enum Command`; `pub fn parse(args: &[String]) -> Result<Command, Usage>`; `pub const USAGE: &str`. `emit.rs`: `pub enum Wrap { V2, Stale, Tty }`, `pub fn wrap_state(env: Option<&str>, stdout_tty: bool) -> Wrap`, `pub const STALE_LINE`, `pub fn emit(body: &[u8], out: &mut impl Write) -> io::Result<()>` (one `write_all`, then `flush`), `pub struct EeError { pub code: Exit, pub msg: String }` with `From<CryptError>`, `From<io::Error>`.

Commit: `feat: ee command parser and wrapper protocol`. Acceptance: cases pass; both modules are pure (no I/O besides the passed writer).

### T5. Unlock chain and hardening

Files: `src/cmd/env/unlock.rs` (tests inside).

1. Tests with fakes (`FakeSource { name, outcome, calls: Cell<u32> }`, `MemCache`, `FakePrompt { answers }`):
   - `first_hit_wins`: sources `[Skip, Keys(K), Keys(K2)]` → `K`; the third is never called. `skip_reasons_collected`: all skip → `UnlockError::Locked { tried }` with every name and reason, in order.
   - `stop_ends_chain`: `[Stop("bad MAGIC_EE_KEY"), Keys(K)]` → error, second not called.
   - `cache_filled_only_by_slow_sources`: a hit from a source with `fills_cache() == true` puts the keys in `MemCache`; a hit from the env source does not. `cache_hit_first`: cache has `K` → no source called.
   - `env_source`: `MAGIC_EE_KEY_FILE` (temp file with the test key) wins over `MAGIC_EE_KEY`; a malformed value → `Stop`; both unset → `Skip`. Pass the environment as a closure `&dyn Fn(&str) -> Option<String>`; do not mutate the process environment.
   - `key_cmd_source`: command `["sh", "-c", "printf '%s' \"$0\"", <test key>]` → `Keys`; output above 4 KiB → `Skip`; exit 1 → `Skip`; a `sleep 5` with timeout 200 ms → `Skip`, child killed; garbage output → `Skip` whose reason does not contain the output.
   - `passphrase_source`: slot from `seal_slot`; prompt answers `[wrong, wrong, right]` → `Keys`; three wrong → `Skip`; no tty (`FakePrompt::none()`) → `Skip("no tty")`; missing `key.age` → `Skip`.
   - `keyid_mismatch_message`: `explain(CryptError::Decrypt, store_id, my_id)` → text with both ids when they differ, "modified or damaged" when equal.
2. Implement:

   ```rust
   pub enum Outcome { Keys(Vec<MasterKey>), Skip(String), Stop(String) }
   pub trait KeySource { fn name(&self) -> &'static str; fn fills_cache(&self) -> bool { false } fn get(&self) -> Outcome; }
   pub trait KeyCache { fn get(&self, keyid: &str) -> Option<Vec<MasterKey>>; fn put(&self, keyid: &str, keys: &[MasterKey], ttl_min: u32); fn clear(&self, keyid: &str); }
   pub trait Prompt { fn secret(&self, label: &str) -> io::Result<Option<SecretString>>; fn choose(&self, question: &str, options: &[&str]) -> io::Result<Option<usize>>; }
   pub fn unlock(chain: &[&dyn KeySource], cache: &dyn KeyCache, keyid: Option<&str>, ttl_min: u32) -> Result<Vec<MasterKey>, UnlockError>;
   pub fn harden(); // umask(0o077); setrlimit(RLIMIT_CORE, 0, 0); linux: prctl::set_dumpable(false); errors ignored
   pub fn default_chain(paths: &Paths, cfg: &Config, prompt: &dyn Prompt) -> Vec<Box<dyn KeySource>>;
   ```

   Sources: `EnvSource`, `KeyCmdSource` (argv array, no shell, stdin null, stderr inherited, wait in a thread with `recv_timeout`, default 60 s), `PassphraseSource`. `TtyPrompt` reads `/dev/tty` with the crossterm reader of `crate::tui` in raw mode, no echo, Backspace handled, Esc/`^c` → `None`. `default_chain` order: env, `keyring::sources()` (empty until T6), `key_cmd`, passphrase. `MAGIC_EE_NO_KEYRING=1` and `MAGIC_EE_NO_CACHE=1` drop the keyring source and use `NoCache` (documented switches; the integration tests set both).

Commit: `feat: ee unlock chain`. Acceptance: cases pass; the chain never prints a key; `harden` has no `unsafe`.

### T6. Kernel-keyring cache and OS keyring

Files: `src/cmd/env/keyring.rs` (tests inside).

1. Tests: `desc_format`: `cache_desc("f2766e98")` = `magic-ee:f2766e98`. `ss_attributes`: map `application=magic`, `service=ee`, `keyid=<id>`. `should_prompt_unlock`: `(display: None, wayland: None)` → false; either set → true. `os_source_over_fake_store`: `OsKeyringSource::new(Box<dyn SecretStore>)` with `MemStore` → `Keys`; a store error "locked" → `Skip("keyring: locked")`; `Ok(None)` → `Skip("keyring: no item")`; a stored value that is not a key list → `Skip`. `kernel_cache_real` is `#[ignore]` (put, get, clear on the real user keyring; run by hand).
2. Implement:

   ```rust
   pub trait SecretStore { fn get(&self, keyid: &str) -> Result<Option<SecretString>, String>; fn set(&self, keyid: &str, value: &SecretString) -> Result<(), String>; fn delete(&self, keyid: &str) -> Result<(), String>; }
   pub struct KernelCache; // cfg(target_os = "linux"): impl KeyCache, every error = miss
   pub fn os_store() -> Option<Box<dyn SecretStore>>; // feature keyring: SecretServiceStore (linux), KeychainStore (macos); else None
   pub fn sources() -> Vec<Box<dyn KeySource>>; pub fn cache() -> Box<dyn KeyCache>;
   ```

   `KernelCache`: user keyring, key type `user`, payload = `format_list` bytes, `set_timeout(ttl_min * 60)` on put **and** on every get (sliding), `invalidate` on clear (calls per S5). Put = `add_key` with a placeholder, `set_timeout`, on error `unlink_key` and miss (a session keyring without `@u` gives `AccessDenied`), then `update` with the payload. `SecretServiceStore`: the async API (not `secret_service::blocking`, which fails under `rt-tokio`) in a current-thread tokio runtime with `enable_all()` per call, the whole call inside `tokio::time::timeout(3 s)`; items in `search_items(..).locked` → "locked"; unlock with `Collection::unlock()` (prompts; `ensure_unlocked` does not) only when `should_prompt_unlock`; label `magic ee key <keyid>`. `KeychainStore`: service `com.boringdevtools.magic.ee`, account = key id. macOS: `cache()` = `NoCache`.

Commit: `feat: ee keyring slot and kernel cache`. Acceptance: cases pass; `cargo build -p magic --no-default-features` builds; CI touches no real keyring.

### T7. Sourcing path, dispatch, wrapper v2, stale wrapper

Changed 2026-12-08 (requirement: every file encrypted): plain files are tagged, offered encryption, never refused.

Files: modify `src/cmd/env.rs`, `src/cmd/init.rs`; create `tests/it/main.rs`, `tests/it/common.rs`, `tests/it/source.rs`.

1. Harness `common.rs`: `struct World { tmp: TempDir }` with `home()`, `store()`, `runtime()` (0700), `key_file()` (0600, test key), and `fn ee(&self, args: &[&str]) -> Command` = `env!("CARGO_BIN_EXE_magic")` + `env` + args, `env_clear()`, then `PATH`, `HOME`, `XDG_DATA_HOME`, `XDG_RUNTIME_DIR`, `MAGIC_EE_KEY_FILE`, `MAGIC_EE_NO_KEYRING=1`, `MAGIC_EE_NO_CACHE=1`, `MAGIC_EE_WRAP=2`, stdin null. `fn seed(&self, name, content)` runs `ee new <name> --from -` with the content on stdin (T7 implements `new --from`; the editor part comes in T9; no hidden test-only command). `fn assert_no_marker(&self)` walks `tmp` and fails on `EE_TEST_PLAINTEXT_MARKER` in any file.
2. Tests `source.rs` (fail: old `run` ignores args):
   - `use_prints_exact_content`: seed `prod` with 3 lines → stdout equals the content byte for byte, exit 0, stderr has `sourced prod`.
   - `stale_wrapper_fails_closed`: without `MAGIC_EE_WRAP` → stdout = `STALE_LINE\n`, exit 0, **and** with an unreadable key file still the same (no unlock attempted).
   - `locked_is_exit_3`: no key source → exit 3, empty stdout, stderr lists the sources tried. `wrong_key_is_exit_4`: key file with `K2` → exit 4, empty stdout, stderr has both key ids.
   - `tampered_is_exit_4` (flip the last byte); `swapped_is_exit_4` (copy `a.age` over `b.age`); `unknown_name` → exit 1; `bad_usage` → exit 2.
   - `plain_noninteractive_warns`: plain file (also one named `bad name`), no tty → stdout `source '<path>'`, stderr warning + `ee migrate` hint, file untouched. `ls_goes_to_stderr`: stdout empty, plain entry tagged `plain`, stderr `error: plain file <x> (run ee migrate)`, exit 1 while any plain file remains (0 after). `binary_not_sourced`: age file with NUL/non-UTF-8 content → exit 1 `not shell text; use ee decrypt <name>`, empty stdout. `decrypt_to_pipe` prints the content without `MAGIC_EE_WRAP`.
   - Unit `plain_action(interactive, asked, answer)`: `(false, _, _)` → `Hint` (warning + `ee migrate` hint, `source` line); `(true, false, None)` → `AskAll` ("N plain files; encrypt all now? [Y/n]"); `(true, true, None)` → `AskOne` ("encrypt <name> now? [Y/n]"); `(true, _, Some(yes))` → `Migrate`; `(true, _, Some(no))` → `SourcePlain` (`source` line + warning; after `AskAll` the caller writes `.ee_migrate_asked`).
   - `history_uses_display_name`: after `ee prod`, `.ee_history` has `prod`, mode 0600.
3. Tests `init.rs` (fail: v1 wrapper): `ee_wrapper_v2` for bash, zsh, fish (skip a missing shell; fail instead when `MAGIC_REQUIRE_SHELLS=1`) with a stub `magic` on `PATH` driven by `STUB_MODE`: `ok` (multi-line with quotes and a comment → both variables set, status 0), `fail` (prints text, exit 3 → status 3, nothing set), `empty` (status 0), `stale` (prints `STALE_LINE` → status 1, message on stderr), `trace` (run under `set -x`, fish `set fish_trace 1`: the value `s3cr3t-trace` is absent from stderr), `bypass` (`ee decrypt x` output is **not** evaluated). Also `script(sh)` contains `MAGIC_EE_WRAP=2` and `MAGIC_INIT_V=2`; keep `wrapper_evals_cd`.
4. Implement `init.rs`: the bash/zsh `ee` function of 2.5 and the fish `ee` function of the spike note (captures first, local `fish_trace`; S2), verbatim, `eee` unchanged, plus `export MAGIC_INIT_V=2` (fish: `set -gx MAGIC_INIT_V 2`) for doctor.
5. Implement `env.rs::run(args)`: `harden()`; `cli::parse` (usage → stderr, exit 2); `store::sweep`; build `Ctx { paths, cfg, entries, wrap }`; one `match` over **all** commands that calls `keycmd::run`, `edit::run_new`, `edit::run_edit`, `manage::run_rm`, `manage::run_mv`, `migrate::run`, `rotate::run`, `exec::run`, `sync::run`; unfinished ones return `EeError { code: Usage, msg: "not implemented" }`. `Err(e)` → `eprintln!("ee: {}", e.msg)`, `process::exit(e.code)`. Interactive = `/dev/tty` openable; questions go through `Prompt::choose`. On any interactive `ee` run (picker or use) with plain files present and no `.ee_migrate_asked`: ask once "N plain files; encrypt all now? [Y/n]"; Y runs `migrate::run`, n writes `.ee_migrate_asked`. Sourcing: resolve the entry → plain: `plain_action`; interactive Y = `migrate::one(ctx, name)` (same 2-phase as `ee migrate`, T10; stub until then) then source the decrypted content through the age path; n or non-interactive = `source '<path>'` + warning (non-interactive adds the `ee migrate` hint) → age: content must be UTF-8 without NUL, else exit 1 `not shell text; use ee decrypt <name>`; `wrap` is `Stale` → print `STALE_LINE`; `Tty` → hint, exit 2; `V2` → read file, `unlock`, `open`, record usage, `emit`. `new --from <file|->`: read, `seal`, refuse an existing name, `atomic_write`; runs `keycmd::ensure_key` (stub: error "run `ee key init`" unless an env key is set). The picker keeps working: Enter goes through the same sourcing function; discovery uses `store::classify`.

Commit: `feat: ee sources encrypted files through wrapper v2`. Acceptance: all cases pass; with no `.age` file the behaviour for plain files equals today's plus one warning.

### T8. Key commands

Files: `src/cmd/env/keycmd.rs`, `tests/it/key.rs`.

1. Tests (no `MAGIC_EE_KEY_FILE` unless stated; passphrases through `--passphrase-stdin`, one line; value `correct horse test only`):
   - `init_writes_slot_and_config`: `key.age` 0600 starts with the age header; `config.json` has `keyid`; `.ee_keyid` equals it; stdout empty. `init_twice_refused`. `init_short_passphrase` (9 characters) → exit 2.
   - `status_prints_no_key`: stderr has the key id and slot list, never `EEK1`.
   - `export_out_file`: `key export --out f --passphrase-stdin` → file 0600 with one `EEK1` line; `export` without `--out` and without a tty → exit 1. `import_rebuilds`: fresh world, `key import --from f` + new passphrase → a file sealed in the first world opens.
   - `passwd_changes_slot`: old passphrase fails, new works, files unchanged (same bytes). `lock_ok_without_cache` → exit 0.
   - Unit: `plan_init(has_slot, has_keyring, flags) -> Vec<Step>` table; `keyring on|off` over `MemStore`.
2. Implement `pub fn run(ctx, cmd: KeyCmd, prompt: &dyn Prompt, store: Option<&dyn SecretStore>, cache: &dyn KeyCache)` and `pub fn ensure_key(…)` (runs init when no slot and no env key exist; used by `ee new`). `--passphrase-stdin` reads lines from stdin instead of the tty. Init order: generate → `seal_slot` → `atomic_write(data, "key.age")` → keyring `set` (failure = warning) → config, `.ee_keyid`; print the "all slots lost = data lost; back up `key.age` or run `ee key export`" notice. `export` without `--out`: alternate screen on `/dev/tty`, wait for a key press, clear.

Commit: `feat: ee key init, export, import, passwd, lock`. Acceptance: cases pass; `rg EEK1` over captured stdout/stderr of every test finds nothing except the export file.

### T9. `ee new`, `ee edit`, `rm`, `mv`

Files: `src/cmd/env/edit.rs`, `src/cmd/env/manage.rs`, `tests/it/edit.rs`.

1. Unit tests `edit.rs`:
   - `temp_base`: `(runtime: Some(dir 0700 owned), _)` → that dir; runtime 0755 or foreign uid → `/dev/shm` when present; neither → `Err(NeedDiskTmp)` unless `disk_tmp`; macOS → `$TMPDIR` + warning flag.
   - `editor_choice`: `VISUAL` > `EDITOR` > `vi`. `editor_argv("vim -u NONE", path)` = `["sh", "-c", "vim -u NONE -n -i NONE --cmd 'set nobackup nowritebackup noundofile' \"$@\"", "vim", path]`; `nvim` same flags; `vi`, `nano`, `hx` → no extra flags.
   - `gui_without_wait`: `code`, `subl`, `zed`, `/usr/bin/code` → `Err`; `code --wait`, `code -w`, `gedit -w` → ok.
   - `guard_wipes`: create a guard, write the marker into its file and a fake swap file → after drop the dir is gone; `wipe_stale`: a `magic-ee.*` dir whose `pid` file names a dead pid is removed, one with the test's own pid stays.
   - `syntax_check("export A=(")` → `Some(_)`; valid text → `None`; text is passed on stdin (assert through a stub `bash` that records argv).
2. Integration tests `edit.rs` with stub editors (shell scripts in the world, `VISUAL=<path>`): `append` adds a line → file re-encrypted, new content, old ciphertext differs; `nochange` → file bytes identical, stderr `unchanged`; `fail` (exit 1) → unchanged, exit 1; `rename_save` (writes `f.new`, `mv` over) → saved; `argv_log` records `"$@"` and its environment → no marker, no `EEK1`, no `MAGIC_EE_KEY`. `new_then_use`; `new_existing_refused`; `edit_locked`: hold `.prod.lock` → exit 1 "being edited"; `rm` removes file and lock; `mv a b` → `ee b` works, `a` gone, `cp a.age b.age` by hand still fails (name check). After each: `assert_no_marker` and the runtime dir has no `magic-ee.*`.
3. Implement:

   ```rust
   pub struct TempGuard { dir: PathBuf, file: PathBuf } // tempfile::Builder::new().prefix("magic-ee.").tempdir_in(base), 0700; file create_new 0600; pid file
   impl Drop for TempGuard { /* each file: overwrite with zeros, sync, unlink; remove dir */ }
   pub fn edit_session(ctx, name: &str, original: Option<Zeroizing<Vec<u8>>>, prompt: &dyn Prompt) -> Result<Outcome, EeError>;
   ```

   Session: lock → read + sha256 of the ciphertext → unlock → guard → block INT, QUIT, TERM, HUP with `SigSet::thread_block` → `sigwait` thread (TERM/HUP: kill the child, drop the guard through a shared `Mutex<Option<TempGuard>>`, `exit(128 + n)`) → spawn the editor with `nix::spawn::posix_spawnp` and an empty signal mask (std `Command` children inherit the blocked mask, S8), `/dev/tty` on stdin/stdout/stderr through `add_dup2`, an `envp` without `MAGIC_EE_KEY*`, `waitpid` → exit ≠ 0 aborts → read back by path → equal = `unchanged` → limits → `syntax_check` (finding: `prompt.choose` edit again / save anyway / abort) → sha256 of the file on disk again (changed: overwrite / save as `<name>-conflict-<unix time>` / abort) → `seal` → `atomic_write`. `rm`: lock, unlink, usage entries stay. `mv`: lock both, open, seal under the new name, write, unlink old.

Commit: `feat: ee new, edit, rm, mv`. Acceptance: cases pass; plaintext exists only in the guard dir and only during the session.

### T10. Migration of plain files

Changed 2026-12-08 (requirement: every file encrypted): covers every non-dot file; nothing is skipped for name or encoding.

Files: `src/cmd/env/migrate.rs`, `tests/it/migrate.rs`.

1. Unit: `plan(entries, existing_age) -> Plan { encrypt: Vec<String>, skip: Vec<(String, Reason)> }` with reasons `Io(String)` and `TooLarge` only. `target(name, existing_age_same: Option<bool>, now)`: no `x.age` → `x.age`; same content → `x.age` (reuse); different content → `x-plain-<unix time>.age` (never overwrite, never skip).
2. Integration: `dry_run_changes_nothing` (tree hash equal); `migrate_all`: plain `a` and `b.env` with the marker → `a.age`, `b.env.age` open to the same content, originals gone, `assert_no_marker`, stderr ends with the "rotate them" notice; `keep_plain` keeps the originals; `non_utf8_migrated`: a non-UTF-8 file → `x.age`, bytes equal; `reserved_name_migrated`: a plain file named `ls` → `ls.age`, reached by `ee use ls`; `age_exists_same`/`age_exists_different` (`x` and `x.age`: reuse / `x-plain-<time>.age`, `x.age` unchanged); `skip_blocks_phase_2`: an unreadable file (mode 000; root ignores modes, so skip this test as root or CI-only) → the readable ones are encrypted, **no** original deleted, exit 1; `one_file`: `migrate::one` encrypts just that file; `idempotent`: second run → "nothing to migrate", exit 0; `needs_key`: no key → exit 3, nothing changed.
3. Implement 2.8: phase 1 per file `seal` → `atomic_write` → read back and `open`; phase 2 only when nothing was skipped: per original overwrite with zeros (same length), `sync_all`, unlink; fsync the dir.

Commit: `feat: ee migrate`. Acceptance: cases pass.

### T11. Key rotation

Files: `src/cmd/env/rotate.rs`, `tests/it/rotate.rs`.

1. Unit over an in-memory `RotateIo` trait (`slots() -> Vec<MasterKey>`, `set_slots`, `files()`, `read`, `write`): `next_step(state) -> Step` for the states of 2.4: one key → `AddNew`; two keys and a file on old → `Reencrypt(name)`; two keys, all on new → `Verify` → `DropOld`. `resume_after_each_step`: run with a fail hook after step n (n = 1..=4 and after each file), then run again → every file opens with `[new]`, slots = `[new]`. `old_never_dropped_on_verify_failure`.
2. Integration: `rotate_end_to_end` (passphrase slot, `--passphrase-stdin`): 3 files, after it the key id changed in config and `.ee_keyid`, files open, the old key file fails with exit 4. `rotate_refused_with_env_key_only` (no slot to update) → exit 1 with the reason.
3. Implement `pub fn run(ctx, …)`: slots are `key.age` (needs the passphrase once), the OS keyring (when the slot exists) and the cache (cleared). Per file: store lock, `open` with `[new, old]` (index 0 = skip), `seal` with new, `atomic_write`.

Commit: `feat: ee key rotate`. Acceptance: cases pass; an interruption at any point leaves every file readable.

### T12. TUI changes

Changed 2026-12-08 (requirement: every file encrypted): plain rows are tagged and offered encryption.

Files: `src/cmd/env.rs`, `src/cmd/env/mask.rs`.

1. Unit `mask.rs`: `mask_line("export A=secret")` = `export A=••••••••`; `A='x y'`, `  export B="q"` masked; `# c`, `source x`, `if …`, `echo hi` unchanged; `A=` unchanged; fixed mask width (no length leak). Unit `env.rs`: `row_suffix(Kind::Plain)` = `plain`; Enter on a plain row → `plain_action` question "encrypt <name> now? [Y/n]" (T7); `key_action(mode, key, filtering)` table: `^n` → `New`, `^e` → `Edit`, `^d` → `ConfirmDelete`, `y` in confirm → `Delete`, any other key → back; `v` in preview toggles `reveal`; Right on an age row → `NeedUnlock` when no key is held, else `Preview`.
2. Implement: `App` gains `keys: Option<Vec<MasterKey>>`, `reveal: bool`, `Mode::Confirm(String)`; unlock on the first Enter, Right or `^e` with `tty.suspend()` … `tty.resume()` around the chain; preview holds `Zeroizing` lines, dropped on leaving the mode; Enter on a plain row asks per file as in T7 (Y: `migrate::one`, then source through v2; n: `source` line + warning); the once-only "encrypt all" ask runs before the picker opens. `^e`/`^n` call `edit::edit_session` (name for `^n` asked on the suspended tty); footers list the new keys. Remove the direct `tui::util::edit_file` call from `env.rs` (the function stays for other callers).

Commit: `feat: ee picker with masked preview and edit keys`. Acceptance: unit cases pass; manual check listed in T17's doc task (picker on a real tty).

### T13. `magic env exec`

Files: `src/cmd/env/exec.rs`, `tests/it/exec.rs`.

1. Unit: `script(n_files)` = `set -a; eval "$(cat <&3)"; … exec "$@"` (exact text in the test). Integration: `exec_sets_env`: `exec prod -- sh -c 'printf %s "$A"'` → stdout value, works without `MAGIC_EE_WRAP`; `exec_two_files_order` (later wins); `exec_locked` → exit 3, command not run; `exec_argv_clean`: the child reads `/proc/$PPID/cmdline` and its own → no marker (Linux only).
2. Implement: decrypt all, then `bash` (else `sh`) `-c <script> magic-ee-exec <cmd…>`; contents go through inherited pipes (fd 3, 4, …) written by a thread, never argv or a file. Extra fds need no `unsafe`: spawn with `nix::spawn::posix_spawnp` + `PosixSpawnFileActions::add_dup2(pipe_r, 3 + i)` (S8; close-on-exec pipes) and `waitpid`, exit with the child's status (no `CommandExt::exec`).

Commit: `feat: magic env exec`. Acceptance: cases pass. Lowest priority: may ship after T18 without blocking.

### T14. `magic doctor` checks

Changed 2026-12-08 (requirement: every file encrypted): plain files are a failure.

Files: `src/cmd/env/diag.rs` (pure + collector), `src/cmd/doctor.rs` (one section), tests inside.

1. Unit `diag::lines(&Facts) -> Vec<Line { level: Ok|Warn|Fail, text, fix }>` (same shape as `share_control_lines`): no slot and no files → one `Ok` "not set up (run `ee key init`)"; slot missing but `.age` files present → `Fail`; key id of config ≠ `.ee_keyid` → `Fail`; keyring unreachable → `Warn`; cache unavailable → `Warn`; 2 plain files → `Fail` with fix `ee migrate`; store mode 0755 or a file 0644 → `Warn` with `chmod`; stale temp dir → `Warn`; `init_v: None` → `Warn` "open a new shell"; `init_v: Some("2")` → `Ok`. No line contains a key or file content.
2. Implement `Facts::collect(paths)` (reads modes, names, config, `MAGIC_INIT_V`; **no unlock**, so "files on an old key" compares only `.ee_keyid` with the config) and print the section "ee secrets" in `doctor::run` after the shell-integration block. Warnings and ee `Fail` lines (plain files included) print as errors but do not raise `required_fail` (doctor exit code unchanged); editing works on bytes (T9), syntax check only for UTF-8 content.

Commit: `feat: doctor checks ee secrets`. Acceptance: cases pass; `magic doctor` never prompts.

### T15. Feature `onepassword`: `op` runner and `ee key store --op`

Files: `src/cmd/env/op.rs`, `tests/it/op.rs` (`#[cfg(feature = "onepassword")]`), `tests/it/bin/op` (stub, `sh`).

1. Stub `op`: keeps documents under `$OP_STUB_DIR/<vault>/<id>`; supports `document create - --title T --vault V --format json`, `document edit <id> - --vault V`, `document get <id> --vault V`, `document list --vault V --format json`, `document delete <id> --archive --vault V`, `whoami`; appends its argv to `$OP_STUB_DIR/argv.log`; `OP_STUB_FAIL=signedout|timeout` for failures. Tests put its dir first on `PATH`.
2. Unit: `argv_create(title, vault, account)` etc. return exact vectors and never contain data; `parse_item(json)` → `{ id, version }`; `parse_list`. Integration: `key_store_op`: after it the stub holds one document whose body is the `EEK1` line, `config.json` has `key_cmd = ["op", "document", "get", <id>, "--vault", "Private"]`, a fresh unlock through `key_cmd` works, `argv.log` has no `EEK1`; `signed_out` → exit 1, config unchanged.
3. Implement `pub trait OpRunner { fn run(&self, args: &[String], stdin: Option<&[u8]>) -> Result<Vec<u8>, OpError>; }` with `RealOp { bin, account }` (30 s timeout, environment inherited minus `MAGIC_EE_KEY*`) and a `FakeOp` for unit tests. Run with `cargo test -p magic --features onepassword op`.

Commit: `feat: ee key store in 1Password (feature onepassword)`. Acceptance: cases pass with the feature; the default build has no `op` symbol (`cargo build -p magic` unchanged in behaviour).

### T16. Feature `onepassword`: `ee sync`

Files: `src/cmd/env/sync.rs`, `src/cmd/env/op.rs` (list/edit helpers), `tests/it/op.rs`.

1. Unit: `decide(local: Option<Sha>, base: Option<Base>, remote: Option<Remote>) -> Action` covers the five rows of 2.10 plus: new local → `Create`; new remote → `Pull`; nothing changed → `None`; both deleted → `Forget`. `state_round_trip` for `.ee_sync.json`.
2. Integration with the stub: `push_new`, `pull_new` (second world, same key), `push_changed`, `pull_changed`, `conflict_keeps_both` (`<name>-conflict-<time>.age` opens, local untouched), `local_delete_archives_remote`, `remote_delete_moves_to_trash`, `bad_remote_never_installed` (stub document = garbage → exit 4 for that name, local unchanged), `dry_run_changes_nothing`, `op_missing` → exit 1 and no local change. `argv.log` and the stub dir contain no marker (documents are ciphertext).
3. Implement: per name take the store lock; pull = get → `open` with the MK → (conflict: `seal` under the conflict name) → `atomic_write`; push = fresh `document get` version check, then `edit`/`create` with the ciphertext on stdin; write `.ee_sync.json` atomically after each name.

Commit: `feat: ee sync with 1Password (feature onepassword)`. Acceptance: cases pass with the feature.

### T17. Docs

Files: `site/pages/docs.md`, `docs/agents/project.md`, `crates/magic/AGENTS.md`.

- `site/pages/docs.md`: rewrite the `ee` section (encrypted files, command table of 2.9, picker keys, first run `ee key init`, backup and recovery with `age -d key.age`, `ee migrate` and "rotate the values", CI use with `MAGIC_EE_KEY_FILE`, scripts: `magic env exec` / `eval "$(MAGIC_EE_WRAP=2 magic env x)"`, limits of 2.4 "Residual risks"); update the data-location table (`~/.local/share/magic/ee/`); note "open a new shell after updating".
- `docs/agents/project.md`: one decision bullet (format, chain, wrapper v2 + `MAGIC_INIT_V`, exit codes 0-4, switches `MAGIC_EE_NO_KEYRING`/`MAGIC_EE_NO_CACHE`, feature `onepassword` off, what stays unverified).
- `crates/magic/AGENTS.md`: tests in `tests/it` (module per topic), `cargo test -p magic --features onepassword`, rule "no `derive(Debug)` on key types, secrets only in `Zeroizing`".
- Manual checks, results into the PR text: `age -d` recovery with age 1.1.1 on a real file; picker on a tty (unlock prompt, masked preview, `^n ^e ^d`).
- Run `pnpm format` and `pnpm agents:index`. Commit: `docs: ee secrets`. Acceptance: `pnpm run ci` passes; no doc promises an unverified item without the mark.

### T18. End-to-end test, leak checks, shells in CI

Files: `tests/it/e2e.rs`, `tests/it/main.rs`, `scripts/ci-extra.sh`.

1. `e2e_bash` (zsh and fish variants; skip rules of T7): one real shell session runs `eval "$(magic init bash)"`, then `ee key init --passphrase-stdin`, `ee new prod --from -` (content with the marker in a value), `ee prod`, `printf %s "$A"` → value; `ee key rotate`; `ee prod` again; a tampered copy → status 4 and the variable keeps its old value. `PATH` has a dir with a `magic` symlink to `CARGO_BIN_EXE_magic`.
2. `leak_scan`: after the session `assert_no_marker` over home, data and runtime dirs; captured stderr of every step has no marker and no `EEK1`; under `set -x` (bash, zsh) the trace has no marker; on Linux a background sampler reads `/proc/*/cmdline` of the session's process group during the run → no marker, no `EEK1`.
3. `crash_scan`: kill `ee edit` (stub editor that sleeps) with SIGTERM → runtime dir clean, exit 143; with SIGKILL → the next `ee ls` wipes the stale dir.
4. `scripts/ci-extra.sh`: on Linux CI, when `zsh` or `fish` is missing, `sudo apt-get install -y --no-install-recommends zsh fish`; then `MAGIC_REQUIRE_SHELLS=1 cargo nextest run -p magic -E 'test(wrapper) | test(e2e)'`, and `cargo nextest run -p magic --features onepassword -E 'test(op)'`. Keep it under about 60 s; skip all of it when `crates/magic` is unaffected.

Commit: `feat: ee end-to-end and leak tests`. Acceptance: all pass locally for the shells present and in CI for the three shells.

## Risks and unverified items

- Still **[U]** after the spike unless it says otherwise (zsh 5.9 and fish 3.7 wrappers passed in the spike); Keychain calls and prompts (no macOS); Secret Service when locked or absent on a real desktop; kernel keyring over SSH and in containers; every `op` flag (the stub encodes assumptions from 2.10); `secret-service 6.0.0` on musl with `cross` (fallback: release builds with `--no-default-features --features portal`).
- `age` API names in T2 and `linux-keyutils`/`secret-service` calls in T6 are from memory of nearby versions: the spike note overrides this plan.
- `ci-extra.sh` adds an apt install to CI time (budget "45 s typical PR"); if too slow, the fix is a template change (`splice`), which this plan does not make.
- Not solved by design (2.4 of round 2, section 4): same-user malware, rollback of a file, swap and hibernation, old plaintext blocks after migration, editors that copy buffers elsewhere, scrollback after `--reveal`.
- Rotation with only an environment key is refused; CI users rotate by re-creating the key file by hand (documented in T17).
- Tests run as root here: mode and ownership checks (`temp_base`, store modes) need one run as a normal user (CI does that).

## Suggested PR split

| PR  | Tasks   | Title                                            | User-visible change                               |
| --- | ------- | ------------------------------------------------ | ------------------------------------------------- |
| 1   | T0      | `docs: ee secrets spike results`                 | none                                              |
| 2   | T1-T4   | `feat: ee crypto, store and parser modules`      | none (dead code behind tests)                     |
| 3   | T5-T8   | `feat: ee encrypted sourcing and key management` | wrapper v2, `ee <name>`, `ee key …`, `new --from` |
| 4   | T9-T11  | `feat: ee new/edit, migrate, rotate`             | editing, migration, rotation                      |
| 5   | T12-T14 | `feat: ee picker, exec and doctor`               | TUI keys, masked preview, doctor section          |
| 6   | T15-T16 | `feat: ee 1Password sync (feature onepassword)`  | none in default builds                            |
| 7   | T17-T18 | `feat: ee end-to-end tests and docs`             | docs; CI runs zsh and fish                        |

"One task per change" holds per commit; each PR is one reviewable step that leaves `main` working. PR 3 must not merge before its stale-wrapper test passes, because it is the first change that old shells can meet.
