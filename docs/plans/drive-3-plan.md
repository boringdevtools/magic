# drive (`dr`), round 3: implementation plan

Input: `drive-1-study.md`, `drive-2-eval.md` (decisions; section numbers below refer to round 2). Subcommand of
the single `magic` binary (`magic drive`, argv0 alias `dr`). No new crates: `toml`, `serde`, `serde_json`, `sha2`,
`getrandom`, `zeroize`, `tempfile`, `anyhow` exist. Three slices, one `feat:` PR each; no changelog fragment.

## 0. Spike (section 6 of round 2): partial, on rclone 1.60.1

T0 session (2026-12-11): the official 1.76.1 `.deb` (dpkg) and `go install` were refused by the permission layer;
`apt-get install rclone` gave **1.60.1** (Ubuntu 24.04), below the floor. Partial spike on local dirs with an
env-only crypt remote (`RCLONE_CONFIG_MD_*`, base32), results **[1.60]**:

- Env-only crypt + `bisync --resync` + normal run: works. Remote tree holds only encrypted names. The workdir
  listing name carries a config hash for env remotes (`…A..MD{5vzBm}_data.path1.lst`): match `*.lst-err` by suffix.
- `rclone mkdir <R>:data` is needed before the first `--resync` (else "directory not found", exit 1).
- `rclone obscure -` with empty stdin prints an obscured empty string (not the hyphen); `magic` writes the line.
- Delete cap: exit **1**, stderr `ERROR : Safety abort: too many deletes (>25%, 9 of 10) on Path1 …` and `Failed to
  bisync: too many deletes`; `*.lst-new` left, listings kept; the next run aborts the same way (no resync needed).
  D8 match string = `too many deletes`.
- Missing check file: exit **2** (not 7 in 1.60), `Bisync critical error: check file check failed`, `Must run
  --resync to recover`; listings renamed to `*.lst-err`. Run without listings: exit 2, `cannot find prior Path1 or
  Path2 listings`. So classification keys on `.lst-err` / "Must run --resync" first, exit 7 second.
- Not in 1.60 (flags unknown): `--resync-mode`, `--conflict-resolve/-loser/-suffix`, `--backup-dir1/2`,
  `--max-lock`, `--recover`. Items (2), (4), (5), (6) of T0 and the lock exit code stay `[T0]` for a ≥ 1.76 run.

Closed from the docs instead (read 2026-12-11; **[V]** = verbatim on the command reference pages, **[S]** = from a
summary of the long bisync page, treat as unverified):

| Item                               | Result                                                                                                                                                             |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `rclone obscure -`                 | **[V]** reads the first line of stdin. With no stdin data it obscures the hyphen itself: `magic` must always write the line                                        |
| Flag names                         | **[V]** `--check-access`, `--check-filename` (default `RCLONE_TEST`), `--workdir` (default `~/.cache/rclone/bisync`), `--max-lock` (minimum 2m, default never)     |
| `--backup-dir1/2`                  | **[V]** "non-overlapping path on the same remote": `<crypt>:trash/<date>` beside `<crypt>:data` fits the wording; with an env-defined crypt remote `[T0]`          |
| `--conflict-suffix`                | **[V]** one string or two comma-separated; `{DateOnly}` **[S]**. Resulting file name with `pathname`: docs show no example `[T0]`                                  |
| `--conflict-resolve newer`         | **[S]** winner copied, loser renamed or deleted per `--conflict-loser`; values `num` (default), `pathname`, `delete` **[V]**                                       |
| Exit codes                         | **[S]** 0 ok, 1 retryable, 2 usage, 7 critical (needs `--resync`). Cap abort: exit 1 + `too many deletes` **[1.60]**; ≥ 1.76 recheck `[T0]`                        |
| Filters change                     | **[S]** rclone keeps an `.md5` beside the filters file and aborts on mismatch. Section 4.1 Q7 stays: `magic` checks first and never starts rclone                  |
| `--resync`                         | **[V]** default mode `path1`; base directories must exist on both sides. "does not delete anything" **[S]**. `--check-access` together with `--resync`: mixed text |
| Lock                               | **[S]** `<workdir>/PATH1..PATH2.lck` with the PID; local only (C1 holds). Exit code of a second run `[T0]`                                                         |
| Crypt                              | **[S]** no common hash, so `size,modtime`; integrity check = `cryptcheck` (S3 `check`)                                                                             |
| Run time on 10k/100k files, memory | Only a docs figure for listing load (1.96 M files: ~30 s, ~1 GB) **[S]**. Own numbers `[T0]`                                                                       |

## Deviations from round 2

- D1 Key encoding: `password` and `password2` are 32 random bytes as 64 hex chars each (no base64 code in the
  crate). ee file `drive-<name>` holds two lines, `password=<hex>` and `password2=<hex>`.
- D2 ee has no API for other tools. Add `pub(crate) fn read_secret(name) -> Result<Zeroizing<Vec<u8>>, EeError>`
  and `write_secret(name, &[u8])` in `cmd/env.rs` (wrap `Ctx` setup, `open_entry`, `crypt::seal`,
  `store::atomic_write`; auto-sync as `ee new`). `emit::{EeError, Exit}` become `pub(crate)`. Locked = exit 3.
- D3 The crate rule "secrets never in a child's env" stays for ee keys. Exception, stated in `crates/magic/AGENTS.md`:
  the obscured crypt passwords go into the env of rclone children only (same exposure as `ee exec`).
- D4 Lease file name carries the time: `lease/<host>.<epoch-seconds>`. No modtime parsing (no time crate); age =
  now − epoch from the name; clock skew between machines above `lease_ttl` weakens the lease (stated in docs).
- D5 `--check-access` is not passed on `init`/`resync` runs. `init` writes `.magic-drive` on both sides first.
- D6 Shared helpers move to a new `cmd/common.rs` (T1): three private copies of `which` exist already.
- D7 Host name: config key `host` (optional) → `/proc/sys/kernel/hostname` → `$HOSTNAME` → `hostname` output;
  lowercased, chars outside `[a-z0-9-]` become `-`.
- D8 `status` classification uses exit code + workdir (`*.lst-err` = `blocked`) + a stderr match for the delete cap;
  the match string is `too many deletes` **[1.60]** (cap = `held`). `.lst-err` or exit 7 = `blocked`, other
  non-zero = `error` (exit 1).
- D9 CI workflows are template-owned: real-rclone tests skip when rclone ≥ 1.76 is absent; installing rclone in CI
  is an owner step (`docs/OWNER_TODO.md`).

## Layout

`crates/magic/src/cmd/drive.rs` + `cmd/drive/`:

| File             | Kind | Content                                                                                                              |
| ---------------- | ---- | -------------------------------------------------------------------------------------------------------------------- |
| `drive.rs`       | IO   | `pub fn run(args)`, dispatch on `args::Action`, `Coded { code, msg }` exit; one `cmd_*` fn per action                |
| `args.rs`        | pure | raw args → `Action` (own parser, as `teach`), `USAGE`                                                                |
| `config.rs`      | pure | `Drive` struct, `parse(text, home)`, defaults, `validate`, `append_drive(text, &Drive) -> String`, `EXAMPLE`         |
| `plan.rs`        | pure | argv builders, `crypt_env`, `filters_text`, `init_case`, `version_ok`, `date_from_epoch`, `crypt_name`, `host_clean` |
| `key.rs`         | both | pure `Key::parse/to_text`, `export_section`; IO `generate`, `load` (ee), `obscure` (stdin)                           |
| `state.rs`       | both | pure `State` (serde), `classify(exit, stderr, has_lst_err) -> Status`; IO load/save (atomic)                         |
| `lease.rs`       | pure | `parse_names`, `decide(mine, others, now, ttl) -> Lease`                                                             |
| `status.rs`      | pure | `line_json(&Row)`, `line_tty(&Row)`, `conflicts(paths) -> Vec<String>`                                               |
| `rclone.rs`      | IO   | `Rclone { bin, env }`: `run(args) -> Out { code, stdout, stderr }`, `version()`, `lsf`, `touch`, `delete`            |
| `watch.rs` (S2)  | both | pure `next(now, &Sched, event) -> Step`; IO loop on `inotifywait`                                                    |
| `mirror.rs` (S3) | pure | `mirror_args`, `due(last, now, interval)`                                                                            |
| `trash.rs` (S3)  | both | pure `expired(dirs, today, days)`; IO list/prune local + remote                                                      |
| `../common.rs`   | both | from `sync`/`backup`/`doctor`: `have`, `which`, `parse_secs`, `expand_home`, `systemctl`, `unit_dir`, `notify`       |

Tests: unit tests beside each pure file. Integration `tests/it/drive.rs` (fake rclone, all slices) and
`tests/it/drive_real.rs` (real rclone on local dirs, skip line when absent or < 1.76), both `mod`s in
`tests/it/main.rs`. Fake: `tests/it/bin/rclone` (sh), copied to `<tmp>/bin` and put first in `PATH` (pattern of
`faketool`): appends argv and the **names** of `RCLONE_CONFIG_*` variables to `$FAKE_RCLONE_LOG`; `version` prints
`$FAKE_RCLONE_VERSION` (default `rclone v1.76.1`); `obscure -` prints `OBS-` + stdin line; any other subcommand
prints `$FAKE_RCLONE_DIR/<sub>.out`, `.err` and exits with the number in `<sub>.exit` (default 0). Test env: `World`
from `tests/it/common.rs` + `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME` under the temp dir.

## Formats

Config `$XDG_CONFIG_HOME/magic/drive.toml`: section 4.4, plus optional `host`, `lease_ttl = "10m"`, `min_gap =
"60s"`, `debounce = "10s"`; `deny_unknown_fields`. Rules: `name` `[a-z0-9_]{1,32}`, unique; `local` absolute after
`~` expansion; `remote` and each mirror contain `:` and differ; `max_delete` 1..=100; durations via `parse_secs`,
`interval` ≥ 60 s; `name_encoding` `base32|base64`. Any violation = exit 2 naming the drive and key.

Crypt remote name `MAGICDRIVE_<NAME>` (upper case), mirrors `MAGICDRIVE_<NAME>_M<n>`. Env per rclone child:
`RCLONE_CONFIG_<R>_TYPE=crypt`, `_REMOTE=<remote>`, `_PASSWORD`, `_PASSWORD2` (obscured), `_FILENAME_ENCODING`.
`encrypt = false`: no env, paths are `<remote>/data` etc.

State `$XDG_STATE_HOME/magic/drive/<name>.json`: `{ "v": 1, "status": "ok|held|blocked|needs resync|error|new",
"last_run": <epoch>, "last_exit": <int>, "filters_sha256": "<hex>", "last_mirror": <epoch>, "conflicts": [..],
"key_exported": bool }`. Workdir `…/drive/<name>/bisync/`, filters file `…/drive/<name>/filters.txt`, local trash
`$XDG_DATA_HOME/magic/drive/<name>/trash/<yyyy-mm-dd>/`.

`status` row (jsonl): `{"name","status","last_run","last_exit","conflicts":n,"key_exported","rclone":"1.76.1"}`;
tty: one aligned line per drive plus a `hint:` line for every status except `ok`.

bisync argv (normal run; `[T0]` may change spellings, the builder is the single place):

```text
rclone bisync <local> <R>:data --workdir <wd> --filters-file <f> --check-access --check-filename .magic-drive
  --resilient --recover --max-lock 2m --create-empty-src-dirs --compare size,modtime
  --conflict-resolve newer --conflict-loser pathname
  --conflict-suffix conflict-<host>-{DateOnly},conflict-remote-{DateOnly}
  --max-delete <n> --backup-dir1 <trash_local>/<date> --backup-dir2 <R>:trash/<date>
  --transfers 4 --checkers 4 [--dry-run] [--force] <args…>
```

Resync: same without `--check-access`, `--max-delete`, plus `--resync --resync-mode path1|path2|newer`.

## Exit codes

0 ok (also: run skipped because another host holds the lease, one stderr line); 1 rclone failure, rclone missing or
< 1.76.0, IO error; 2 usage, invalid config, unknown drive, refused `init`, non-tty without `--yes`; 3 ee key
locked; 4 drive `blocked`, `held` or `needs resync` (no rclone sync call is made in these states, except `once
--force` on `held`). With several names: every drive runs, the exit code is the highest. stdout = data only
(`status`, `key export`, `trash`); everything else on stderr.

## Tasks

Order inside a slice is top to bottom; "parallel" = separate implementer sessions on barely overlapping files.
Every task: tests first, then code, then `cargo test -p magic` + `pnpm check`.

### S1: one-shot sync

| Task | Depends      | Parallel with | Files                                                                          |
| ---- | ------------ | ------------- | ------------------------------------------------------------------------------ |
| T0   | rclone ≥1.76 | T1 to T6      | `tests/it/drive_real.rs` (spike part), `docs/plans/drive-4-spike.md`           |
| T1   |              | T0, T2        | `cmd/common.rs`, `cmd/mod.rs`, `cmd/sync.rs`, `cmd/sync/{config,plan}.rs`      |
| T2   |              | T0, T1        | `main.rs`, `cmd/mod.rs` (one line), `cmd/drive.rs`, `drive/{args,config}.rs`   |
| T3   | T2           | T4, T5, T6    | `cmd/env.rs`, `cmd/env/emit.rs`, `drive/key.rs`, `crates/magic/AGENTS.md`      |
| T4   | T2           | T3, T5, T6    | `drive/plan.rs`                                                                |
| T5   | T2           | T3, T4, T6    | `drive/{state,status}.rs`                                                      |
| T6   | T2           | T3, T4, T5    | `drive/lease.rs`                                                               |
| T7   | T1 to T6     | T8            | `drive.rs`, `drive/rclone.rs`, `tests/it/{drive.rs,main.rs,bin/rclone}`        |
| T8   | T1           | T7            | `cmd/doctor.rs`, `docs/agents/project.md`, `docs/OWNER_TODO.md`, site doc page |

- **T0 spike.** Real rclone, two local dirs as machines A and B (two workdirs), one local dir as the remote behind
  an env-defined crypt. Record in `drive-4-spike.md`: (1) env-only crypt + bisync + `--backup-dir2` works; (2) file
  names after a both-sides edit with the suffix pair; (3) exit code and stderr of a delete-cap abort, of a missing
  check file, of a run without listings, of a second run on a held lock; (4) `--resync` path1/path2/newer with a
  file deleted on one side; (5) A and B overlapping on one remote (expected damage, input for lease docs); (6) run
  time and peak RSS for 10k and 100k small files, changed and unchanged. Then fix `plan.rs` constants, D8 match
  string and the conflict glob. Acceptance: every `[T0]` in this file has a recorded answer or a stated new risk.
- **T1 common.** Tests: existing `sync` tests stay green; moved unit tests for `parse_secs`, `expand_home`,
  `linger_enabled`. `unit_text(exe, tool)`, `unit_name(tool, job)`, `notify(title, msg)` take the tool name. No
  behaviour change in `sync` (`backup`/`doctor` copies stay; out of scope). Acceptance: `magic sync` output and unit
  text byte-identical (golden assert on `unit_text("/x", "sync")`).
- **T2 skeleton, args, config.** Tests: `args` table (every form in "CLI" below, unknown flag = usage error);
  `config` parse/defaults/each validation rule; `append_drive` round-trips through `parse`; `aliases()` test in
  `main.rs` gains `dr`. Code: `Cmd::Drive`, `alias("dr")`, OVERVIEW line; every action dispatches to a `cmd_*` stub
  returning exit 2 "not implemented" so later tasks only fill bodies. Acceptance: `magic drive --help` and `dr`
  print usage, exit 0; bad config = exit 2.
- **T3 key.** Tests: `Key::parse` (order, missing line, bad hex, extra text), `export_section` golden (a
  `[<name>-crypt]` block for `rclone.conf` with plain values and the note to run `rclone obscure`), `read_secret`
  / `write_secret` round trip in `tests/it` with the `World` key, locked key = exit 3. Code: D1, D2, D3; `Key`
  fields in `Zeroizing`, no `Debug`. `obscure(rclone, plain)` writes `<plain>\n` to the child's stdin.
  Acceptance: no password in argv (asserted on the fake's log in T7).
- **T4 plan.** Tests (table per fn, exact argv): `bisync_args` normal/dry/force, `resync_args` ×3 modes,
  `crypt_env` with and without `encrypt`, `filters_text` (excludes + `.magic-drive` kept), `init_case(local_state,
  remote_state, has_state, merge)` → `Push|Pull|Merge|Refuse|Held` (all 3×3 cells of section 4.2 "First sync"),
  `version_ok("rclone v1.76.0")`/`1.75.9`/`v1.80.0-beta`/garbage, `date_from_epoch` (leap years, 1970, 2100),
  `host_clean`. Acceptance: no IO in the file.
- **T5 state, status.** Tests: `classify` table (0, 1, 2, 7, cap text, `.lst-err`), serde round trip and unknown
  `v`, `line_json`/`line_tty` goldens, filters hash change → `needs resync`. Atomic save via
  `teach::store::write_atomic` (make it `pub(crate)` if needed).
- **T6 lease.** Tests: `parse_names` ignores junk; `decide`: no others → `Take`; other host younger than ttl →
  `Skip(host)`; older → `Take`; after touch, both present → smaller host name `Keep`, other `Release`; own stale
  files listed for cleanup.
- **T7 wiring.** Fake-rclone tests in `tests/it/drive.rs`: floor (`v1.75.0` = exit 1, message names 1.76.0); `init`
  push / pull / refuse (exit 2) / `--merge` shows the dry run then needs `--yes`; `init` writes config, key, check
  files, state, never overwrites a drive of the same name; `once` call order `version → obscure → lsf lease → touch
  → lsf → bisync → delete lease`; lease of another host = no bisync call, exit 0; bisync exit 7 = state `blocked`,
  next `once` exits 4 without calling bisync; changed `exclude` = exit 4, hint names `drive resync`; `--force` only
  from `held`; `resync` on non-tty without `--yes` = exit 2; `key export` to a pipe without `--yes` = exit 2, sets
  `key_exported`; `key import` from stdin; `status` jsonl on a pipe. Real-rclone tests (`drive_real.rs`, skip if
  absent): init push from A, init pull on B, edit on A reaches B, delete on A lands in B's local trash, both-sides
  edit leaves two files, remote tree holds no plaintext name. Acceptance: all above green; the real set green on a
  machine with rclone ≥ 1.76 (owner or T0 session).
- **T8 doctor, docs.** Tests: pure `drive_lines(have, rclone_version, watches, dirs)` → Ok/Warn rows (rclone
  missing, < 1.76, no inotifywait, `max_user_watches` < directory count). `TOOLS` gains `drive` (rclone,
  inotifywait, systemctl). `project.md` decision entry; OWNER_TODO: provider recipes (Storage Box, B2), CI rclone.

### S2: daemon

| Task | Depends | Parallel with | Files                                                    |
| ---- | ------- | ------------- | -------------------------------------------------------- |
| T9   | S1      | T11           | `drive/watch.rs`, `drive.rs` (`cmd_run` body)            |
| T10  | T9      | T11           | `drive/status.rs`, `drive/state.rs`, `drive.rs` (notify) |
| T11  | S1      | T9, T10       | `drive.rs` (`cmd_install`, `cmd_uninstall`), `common.rs` |

- **T9 run loop.** Pure `next`: events inside `debounce` collapse; no run sooner than `min_gap` after the last;
  full pass every `interval`; an event during a run = one immediate re-run; states `held|blocked|needs resync` =
  no bisync, re-check state every `interval`; inotify failure = `Backoff` (10 s) then interval-only. Tests: step
  table with a fake clock; fake `inotifywait` in `tests/it/bin` (exits 0 once, then sleeps) proves two bisync calls.
  One thread per drive (as `sync`). `inotifywait -q -r --timeout <interval> -e modify,create,delete,move <local>`.
- **T10 notify, conflicts.** `conflicts()` walks `local` for `*conflict-<host>-*` / `*conflict-remote-*` (glob from
  T0); new names since the stored list → one `notify("magic drive <name>", …)` each, list saved. Status changes to
  `held`/`blocked` notify once. Tests: pure diff old/new; fake `notify-send` logs one call for two runs.
- **T11 install.** `magic-drive@.service` (`ExecStart="<exe>" drive run %i`), never overwritten without `--force`,
  `enable --now magic-drive@<name>`, Linger hint; `uninstall` = `disable --now`. Tests: unit text golden; fake
  `systemctl`/`loginctl` argv log. Acceptance (S2): `drive run docs` with fakes syncs on start, on an event and on
  the interval; exits 2 for an unknown drive.

### S3: mirrors, trash, check

| Task | Depends | Parallel with | Files                                          |
| ---- | ------- | ------------- | ---------------------------------------------- |
| T12  | S2      | T13, T14      | `drive/mirror.rs`, `drive.rs` (after-run hook) |
| T13  | S1      | T12, T14      | `drive/trash.rs`, `drive.rs` (`cmd_trash`)     |
| T14  | S1      | T12, T13      | `drive.rs` (`cmd_check`), `drive/plan.rs`      |

- **T12 mirrors.** After a bisync exit 0 and `due(last_mirror, now, mirror_interval)`: per mirror `rclone sync
  <local> <Rm>:data --filters-file <f> --backup-dir <Rm>:trash/<date> --max-delete <n> --transfers 4`. A failing
  mirror = warning + notify, drive status unchanged, exit code of `once` 1. `init --mirror` only records it; first
  mirror run creates `data/`. Tests: `mirror_args` golden, `due` table, fake: no mirror call after a failed bisync.
- **T13 trash.** `drive trash <name>` lists local and remote trash dates with sizes (`rclone size --json`);
  `--prune` removes dated dirs older than `trash_days` (local `remove_dir_all`, remote `rclone purge
  <R>:trash/<date>`, mirrors too); `run` prunes once a day. Tests: `expired` table (only `yyyy-mm-dd` names, never
  today), fake argv, real local prune in a temp dir.
- **T14 check.** `drive check <name>` = `rclone cryptcheck <local> <R>:data --filters-file <f> --one-way`; exit 0
  match, 1 differences (count on stderr); `encrypt = false` uses `rclone check`. Tests: argv golden, exit mapping.

## CLI (final)

Section 4.3 unchanged, plus: `drive init … [--host <h>]`; `drive once` with no name = all drives; `status
[--format jsonl|pretty]`; `drive config` prints the file path. `--dry-run` never takes the lease and never writes
state.

## Unverified after this plan

Everything marked `[T0]`; real providers and modtime precision; two real machines and the lease under clock skew;
systemd on a real session; `notify-send`; watch limits on big trees. bisync risk (C13) stays accepted.

## Decisions taken while implementing S1

- D10 `classify` order: workdir `*.lst-err`, stderr `Must run --resync` or exit 7 = `blocked`; stderr `too many
  deletes` = `held`; 0 = `ok`; else `error`. (1.60 reports critical errors as exit 2, see section 0.)
- D11 `init` runs `rclone mkdir <R>:data` before the first `--resync` (section 0).
- D12 `drive_real.rs` skips below 1.76.0; this session only had 1.60.1, so the real set is unrun.
- D13 Lease file removal = `rclone deletefile`; `lsf` exit 3 (dir not found) on `lease/` = no lease.
- D14 `init` reuses an existing ee `drive-<name>` key (second machine after `key import`), else generates and stores
  it only after the refuse/held checks and the merge confirmation; `--no-encrypt` uses no key.
- D15 `init --host` writes a top-level `host` only when the config has none (else warning, config wins).
- D16 `once` on a drive without state or status `new` = exit 4 + resync hint; `--force` is passed through for
  `held`, `ok` and `error`. `resync` and `once` take the lease, `init` does not; a failed resync = `needs resync`,
  a good one removes stale `*.lst-err`.
- D17 `status` pretty prints the `hint:` lines on stdout under each row; `key import` exits 2 on bad input or an
  existing key.
- D18 S2/S3 shipped (T9-T14). `sync` and `cryptcheck`/`check` use `--filter-from` (`--filters-file` exists only for bisync; checked on rclone 1.60.1, as were `lsf --dirs-only`, `size --json`, `purge`, `cryptcheck --one-way` "N differences found", dir not found = exit 3). Mirror `--max-delete` is a file count (rclone has no percent for `sync`). `run` starts `inotifywait` before each pass (a change during the pass ends it at once = one immediate re-run); failure = notify, 10 s, then interval-only; blocked/held/needs resync = no bisync, sleep `interval`. Mirror pass runs after a good bisync when `due`; failure = warning + notify, status unchanged, exit 1. Unit tests plus fake-rclone/inotifywait/systemctl/notify-send integration tests; systemd and real watch limits stay unverified.
- D19 Plain mirrors: `mirrors` entries are strings (follow the drive's `encrypt`) or `{ remote, encrypt }`; `encrypt = true` on a mirror of an `encrypt = false` drive = config error (exit 2). The crypt env `MAGICDRIVE_<NAME>_M<n>` exists only for encrypted mirrors; `n` stays the position in `mirrors`. `trash` resolves each mirror's path by its own kind; `check` still compares the primary only. Providers: iCloud (`iclouddrive`) is weak: needs Advanced Data Protection off, re-auth with 2FA every so often; Dropbox re-uploads a file when only its modtime changes and is case-insensitive (so base32, not base64, names if encrypted). Untested against real providers.
