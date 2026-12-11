# ee sync: truly bidirectional, minimal `op` calls

Scope: `crates/magic/src/cmd/env/{sync,op}.rs`, `env.rs`, `cli.rs`. Analysis only; no code changed.

## Verified state

- `decide()` (sync.rs:87) is a correct 3-way table: Pull/Push/Conflict/Trash/Archive/Forget. Full `ee sync` (sync.rs:819, `only=None`) covers every local, remote and state name, so it is bidirectional.
- Pull downloads only when `id`/`version` differ from the state (sync.rs:97,102). A run with no change costs 1 `op document list` and local sha256 only, with no decrypt and no `get`.
- Remote delete becomes local Trash (sync.rs:94,513), recoverable from `trash/`.

## Gaps

1. **Auto-sync is push-only.** `auto` passes `only` = names the command changed (sync.rs:770, env.rs:887). The name set is `only ∪ pending` (sync.rs:620). Names changed only on another machine are never visited.
2. **Nothing pulls before use.** `exec`, `decrypt`, `ls` and `show` read the local store only. The sole nudge is `remind()` (sync.rs:804), which counts local `pending` names and never looks at the remote.
3. **No restore path.** There is no `ee restore` or `ee pull`; cli.rs has only `Sync` and `Op{Setup,Status,Off}`. A local file deleted by accident gives `(None, Some(base), Some(r))`, which decides `Archive` (sync.rs:98,507). The next `ee sync` therefore deletes the remote copy, and every other machine then Trashes its own copy (sync.rs:94). A single `rm` or disk loss propagates everywhere.
4. **Damaged local file cannot be repaired.** A corrupt `.age` file hashes differently, so `decide` returns Push. The pre-push `open()` fails with an integrity error (sync.rs:473), the name is stuck in `pending`, and no command re-fetches the remote.
5. **Fresh machine.** With no state and no local files, `(None,None,Some)` gives Pull (sync.rs:92), so the logic works. Untested end to end: there is no integration test for "empty store, no state, remote has N items". The master key must come from somewhere first (`ee key` / op key vault); that flow is unverified here.
6. **Conflict (sync.rs:560).** The remote copy is saved as `<name>-conflict-<t>` and the local file wins on the next push. This is safe, but the conflict copy is itself synced as a new name, so it spreads. This is acceptable; document it.
7. **`ee op status` (sync.rs:194)** is local-only (state vs files). It never compares with the remote, so it cannot report "remote is newer".

## `op` call count (current)

| action              | calls                                                |
| ------------------- | ---------------------------------------------------- |
| list (once per run) | 1                                                    |
| Create              | 2 (`create`, `item get` for version)                 |
| Push                | 3 (`item get` guard, `edit`, `item get` for version) |
| Pull                | 1 (`get`) + 1 local decrypt                          |
| Archive             | 2 (`item get` guard, `delete`)                       |
| Trash/None/Forget   | 0                                                    |

`document list` JSON is parsed for `version` (op.rs:195, defaults to 0 if absent). Whether real `op document list` returns `version` is unverified; if not, every name needs an `item get`. Check this first (T0).

## Decisions

- D1. Restore is explicit: `ee restore <name>|--all` forces remote -> local for existing remote items. The remote always wins, and it needs a key.
- D2. A missing local file with a remote item and a base becomes **Pull**, not Archive, unless the name is tombstoned. `ee rm` and `ee mv` (source name) add it to `state.deleted` before syncing; the targeted sync archives it and then drops the tombstone. This makes deliberate deletes propagate and accidents self-heal. A full `ee sync` on a tty asks per such name (restore from remote / delete remote / skip); with no tty it restores.
- D3. Targeted and auto runs also visit remote-changed names: `remotes` whose `id`/`version` differ from the state or that are absent from the state. This costs 0 extra `op` calls (the list is already fetched) plus a `get` per truly changed name.
- D4. A throttled pull-before-use. `exec` and `decrypt` call `sync::refresh` in pull-only mode, at most once per `op.pull_interval` (default 86400 s = daily; 0 = off; `MAGIC_EE_NO_REFRESH=1`). State gets `checked: u64`. Offline or locked gives one warning and uses the local copy. Cost: 1 `list` per interval.
- D5. Keep the pre-write `item get` guard (it is the race protection). Drop the post-write `item get` only if T0 shows `edit`/`create` output carries the version.

## Tasks (TDD; test first, then change)

0. **T0 spike.** Check real `op document list/edit/create --format json` for `version`. Test: parse fixture of real output. Files: op.rs (`parse_list` tests), `docs/plans/ee-secrets-4-spike.md`.
1. **Restore.** Test: remote exists, local deleted or corrupt, base present -> `restore` replaces the file and the state; the old corrupt file moves to `trash/`. Change: `Action::Pull` forced via `decide_restore(local, base, remote)` (pure), `Command::Restore{name|all}`, `sync::restore`. Files: sync.rs, cli.rs, env.rs.
2. **Tombstones.** Tests: (a) `decide` table: `(None, base, remote)` with a tombstone -> Archive, without -> Pull; (b) `ee rm` then auto-sync archives the remote and clears the tombstone; (c) manually deleting the file and running a full sync restores it. Change: `State.deleted: BTreeSet<String>` (parse/to_json, back-compatible), `manage::run_rm/run_mv` record it, `decide` takes `deleted: bool`. Files: sync.rs, manage.rs.
3. **Auto pulls remote changes.** Test (fixture): another machine pushed v4; the local `edit` of a different name also pulls v4 for the first; a failing pull goes to `pending`. Change: in `sync()` with `Some(o)`, extend names with `remote_stale(remotes, state)` (pure). Files: sync.rs.
4. **Refresh before use.** Tests: pure `due(checked, now, interval)`; refresh in pull-only mode never pushes, never archives and never creates conflicts silently (a conflict is still saved); skipped when the key is locked and `op` is off. Change: `sync::refresh(ctx)`, `Mode::PullOnly` filtering `act` to Pull/Trash/Forget/Conflict, `state.checked`, hook in env.rs for Exec/Decrypt/Ls. Files: sync.rs, env.rs, op.rs (`pull_interval` setting).
5. **Fresh machine e2e.** Test in `tests/it`: empty store and no state, a fake `op` with 3 items -> `ee sync` writes 3 files, each opens, state is complete, and a second sync makes 0 `get`/`edit` calls. Files: `tests/it/*.rs`.
6. **Status shows the remote.** `ee op status --remote` prints "N to pull, M to push, K conflicts" from `decide` over 1 list (no get). Test with the fixture. Files: sync.rs (`remote_counts`), op.rs.
7. **Call-count regression.** Add a recording runner to the fixture and assert the table above (no change = 1 call). Then apply D5 if T0 allows (Push 2, Create 1). Files: sync.rs tests, op.rs.

Order: T0, T1, T2, T3, T5, T4, T6, T7. T1 and T2 can ship alone; T3 and T4 touch the same `sync()` code, so run them sequentially.

## Efficiency notes

- One `list` per command; never list per name. Names that need no action get 0 calls and no decrypt.
- Decrypt only what is written or adopted (pull, push, conflict); a `None` decision never decrypts.
- Refresh costs exactly 1 call per interval, and `get` only for changed versions.
- `get` is the only transfer of content; a possible further saving is `op document get` of N items in parallel threads (the runner is sync; not worth it before T0).

## Decisions from the user

1. A missing local file restores from the remote; on a tty `ee sync` asks first (T2 adds the prompt, `--yes` = restore).
2. Refresh before use at most once a day (`op.pull_interval` = 86400).
3. Conflict: local wins on the next push, remote kept as `-conflict-` (unchanged).
4. Fresh machine: the user sets the master key (`ee key` / `MAGIC_EE_KEY_FILE`). `ee sync` never fetches it; with no key it exits 3 (locked). T5 uses `MAGIC_EE_KEY_FILE`.

No open questions left; T0 may add one (does `op document list` return `version`).
