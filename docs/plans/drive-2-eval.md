# drive, round 2: evaluation and decisions

Input: `drive-1-study.md`. Output: every decision round 3 needs. No code changed, nothing run against rclone or a
provider (rclone is not installed here). Marks: **[V]** read on the cited page on 2026-12-11 by research subagents,
or in this repo; **[U]** not verified. **[V]** repo: alias `dr` is free in `main.rs`; `sync` lives in
`cmd/sync.rs` + `cmd/sync/{config,plan}.rs`; crates present: `sha2`, `age`, `getrandom` (no `hkdf`, no `notify`).

## 1. Verification of round 1

| Round-1 claim                                  | Result                                                                                                                                                                                                                                                                                                                                                                                                                               |
| ---------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| bisync "stable since v1.71"                    | **[U]**: the bisync page states no status and still calls it an advanced command with data-loss warnings. Latest rclone 1.76.1 (2026-12-09) **[V]**                                                                                                                                                                                                                                                                                  |
| "two machines rely on the remote lock file"    | **Wrong.** The lock is local (`~/.cache/rclone/bisync/*.lck`) **[V]**. Nothing stops two machines from running bisync on one remote at once                                                                                                                                                                                                                                                                                          |
| `--conflict-suffix … -<host>`                  | No host token; only date variables. Two comma-separated values (path1, path2) are allowed **[V]**. `magic` writes the host name into the string                                                                                                                                                                                                                                                                                      |
| `--max-delete 10`                              | It is a percentage of files, default 50 **[V]**. 10% blocks normal work in small folders                                                                                                                                                                                                                                                                                                                                             |
| `--resync` "cannot propagate deletes"          | Holds in effect: path1 wins by default, modes `path1 path2 newer older larger smaller` **[V]**; deleted files come back. Whether resync can delete: docs silent **[U]**                                                                                                                                                                                                                                                              |
| Env form for crypt passwords                   | **[V]**: a whole remote can be defined by env: `RCLONE_CONFIG_<NAME>_TYPE=crypt`, `_REMOTE`, `_PASSWORD`, `_PASSWORD2`; passwords must be obscured. `RCLONE_CONFIG_PASS` and `--password-command` exist **[V]**                                                                                                                                                                                                                      |
| `--backup-dir` with bisync                     | **[V]**: `--backup-dir1/2` since 1.66, same remote as the path, no overlap                                                                                                                                                                                                                                                                                                                                                           |
| Storage Box hashes over sftp                   | **[U]** (shell `md5sum`); irrelevant: crypt exposes no hashes anyway. New **[V]**: 10 concurrent connections, port 23; BX11 has 10 snapshots, BX21 20                                                                                                                                                                                                                                                                                |
| pCloud "modtime" = good fit                    | **Wrong.** Setting modtime needs a re-upload, as on Dropbox **[V]**. Fit: fair                                                                                                                                                                                                                                                                                                                                                       |
| Prices                                         | **[V]**: Storage Box BX11 €3.20 / BX21 €10.90; Hetzner Object Storage €6.49 incl. 1 TB + 1 TB egress, then ~€6.35/TB and €1/TB, versioning + object lock; B2 $6.95; iDrive e2 $6 (1 TB min); Storj $7 + $7 egress, $5 min; Wasabi $7.99 (1 TB, 90 days); R2 $18.50/TB ($15 only for subscriptions from before 2027-01-01, until 2027-03-15); pCloud 2 TB lifetime $499; Dropbox Plus $9.99/mo; Proton Duo 2 TB $19.99/mo (two users) |
| Still **[U]**                                  | B2 object lock and request prices; iDrive e2 EU region; R2 EU jurisdiction; AWS, Scaleway, OVH prices; Koofr 2.5 TB price; Filen (page shows 2 TB €8.99/mo); pCloud yearly; inotify default limits                                                                                                                                                                                                                                   |
| restic 0.20.0 "latest"                         | Conflict: a second lookup found 0.19.1 (2026-07-05). **[U]**; not needed for v1                                                                                                                                                                                                                                                                                                                                                      |
| OneDrive needs rclone ≥ 1.76 before 2027-04-01 | **[V]** for Business/SharePoint; Personal not stated. Google Drive: shared client_id retired in 2026, own client_id required **[V]**                                                                                                                                                                                                                                                                                                 |
| bisync fixes                                   | **[V]** changelog: 1.74.2 `--conflict-loser pathname` with `newer`; 1.75.1 failed empty-file transfers recorded as synced; 1.76.0 `--max-delete`, conflict-winner listing, endless retry; 1.76.1 empty lock file                                                                                                                                                                                                                     |
| Field reports 2026 (forum, snippets only)      | **[U]**: "bisync erases onedrive remote, even the RCLONE_TEST file" (March); "does not copy the winner file" (May)                                                                                                                                                                                                                                                                                                                   |
| `inotifywait -r`                               | **[V]** man page: setup on big trees is slow and events during setup are lost; events in a new subdirectory can be missed                                                                                                                                                                                                                                                                                                            |

## 2. Critique of round 1

Holds: stock rclone as a process; bisync on crypt; remote = plain rclone crypt tree (R7); key option B; explicit
resync; `inotifywait` + interval; sync is not backup.

| #   | Finding                                                                                                                                                                                                                                                                 |
| --- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| C1  | Data-loss hole: no cross-machine lock (section 1). Two laptops with a 5-minute timer will overlap. Listings then disagree with the remote, which is the documented path to exit 7 or wrong deletes. `magic` must add a remote lease                                     |
| C2  | Weak: safety rested on `--max-delete` alone. A percentage cap does not protect one important file, and overwrites are not deletes. Reversibility must come from trash dirs (`--backup-dir1/2`) on both sides; the cap is the second line                                |
| C3  | Missing: first sync. `--resync` with path1 = local overwrites newer remote files on a second machine, and an empty or unmounted local folder is a valid path1. `init` needs three explicit cases and must refuse the ambiguous one                                      |
| C4  | Weak: "star as opt-in". Each pair resolves conflicts alone, loser copies spread to the other remotes as normal files, N listings per cycle, and C1 times N. No test here can cover it. Drop it                                                                          |
| C5  | Weak: primary → mirror "remote to remote". Different backends cannot copy server-side: data flows through the machine, with egress from the primary. And the mirror would copy the primary before local conflicts settle                                                |
| C6  | Scale: every run lists both sides fully; crypt compares size + modtime only. sftp has no fast listing; 100k files over 10 connections per 5-minute poll is not realistic **[U: no measurement]**. bisync is an engine for a documents folder, not for `$HOME`           |
| C7  | Scope: "proper system backup" is not met by any sync design. rclone keeps no owner, mode or xattrs on these remotes, special files are skipped, and history = trash only. Say so in `init` output and docs; do not present `drive` as a backup                          |
| C8  | Weak: change detection. Correctness must not depend on inotify (limits, lost events, section 1). It is a trigger only; the interval pass is the guarantee. That is already true for bisync (full listing), so no `notify` crate and no overflow handling                |
| C9  | Missing: key loss. With option B the crypt passwords sit in one ee file. Lose the ee key and every machine's local copy: the remote is noise. Mitigation is procedural: `init` shows the export once, the ee file syncs to 1Password, `status` reminds until exported   |
| C10 | Missing: key delivery detail. Passwords must be obscured; `rclone obscure` on argv leaks them to `ps`. Use `rclone obscure -` (stdin) **[U]** per run, then env on the child only. The ee file holds the plain values (obscure is reversible, so no gain in storing it) |
| C11 | Missing: filters. A changed filter list makes rclone abort until `--resync` **[V]**. `magic` must detect the change itself and say what to do                                                                                                                           |
| C12 | Over-scoped for v1: `rclone rcd` progress, `check` on a timer, `union`, mount, restic engine, peer role, synced ignore file                                                                                                                                             |
| C13 | Risk accepted, stated: bisync has open reports (section 1) and is the only stock engine that meets R1 + R7. Everything `drive` adds is defensive: lease, trash, caps, explicit resync, version floor, dry-run first                                                     |

## 3. Options scored

1 = bad, 5 = good. Safety = C1 to C3 covered; effort = less work is higher.

| Option                                                           | R1 two-way | R2 N remotes | R3/R6 crypt + key | R5 safety | R7 stock recovery | Effort | Testable here | Sum    |
| ---------------------------------------------------------------- | ---------- | ------------ | ----------------- | --------- | ----------------- | ------ | ------------- | ------ |
| A. Extend `sync` jobs (`crypt`, `remotes` keys)                  | 4          | 3            | 3                 | 2         | 5                 | 4      | 3             | 24     |
| **B. New `drive`: bisync + crypt, one primary, local → mirrors** | 4          | 4            | 5                 | 4         | 5                 | 3      | 4             | **29** |
| C. `drive`, star (bisync per remote)                             | 4          | 5            | 5                 | 2         | 5                 | 2      | 2             | 25     |
| D. Own engine on `rclone rcd` + state database                   | 5          | 5            | 5                 | 3         | 5                 | 1      | 2             | 26     |
| E. restic only (no sync)                                         | 1          | 4            | 4                 | 5         | 2                 | 4      | 3             | 23     |

Decision: **B**. A fails on safety: `sync` jobs are pass-through argv with no state, key, lease or init rules, and
adding them makes every job key conditional. D is the right long-term engine and the wrong first step.

## 4. Decisions

### 4.1 Answers to the 8 questions

| Q   | Decision                                                                                                                                                                                                    | Reason                                                   |
| --- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------- |
| 1   | `drive` = sync only. History later, as a separate round: `backup` with `engine = "restic"` on the same remotes. v1 history = trash dirs (30 days) + provider snapshots                                      | C7; one job per tool; restic facts still **[U]**         |
| 2   | Option B: random crypt `password` + `password2` (32 bytes each, base64) in the ee store file `drive-<name>`. One key per drive, used for the primary and all mirrors. `drive key export\|import`            | No new crate; ee rotation does not force a re-upload; C9 |
| 3   | One primary (bisync) + mirrors. No star, no `peer` role                                                                                                                                                     | C4                                                       |
| 4   | New command `magic drive`, alias `dr`. `sync` and `backup` stay as they are; the watcher loop and unit writer move to shared functions. `sync` `mode = "bisync"` stays pass-through, its docs point here    | Section 3                                                |
| 5   | local → mirror: `rclone sync <local> <mirror-crypt>:data --backup-dir <mirror-crypt>:trash/<date>` after a bisync run with exit 0, at most once per `mirror_interval` (default 1 h). Machine must be on     | C5; no egress; local is the settled state                |
| 6   | Floor rclone 1.76.0, checked with `rclone version` at start; older = exit 1 with the reason. Docs recommend 1.76.1                                                                                          | Section 1 fixes                                          |
| 7   | v1: static `exclude` list in `drive.toml`, written to a filters file. `magic` stores its sha256 in state; a change = status `needs resync`, exit 4, no rclone call. Synced ignore file: later               | C11                                                      |
| 8   | Recipes: Hetzner Storage Box (primary) and Backblaze B2 (mirror). They cover sftp and object storage. Koofr third, after v1. All recipes stay **[U]** until the owner runs them (`docs/OWNER_TODO.md` item) | No accounts here                                         |

### 4.2 Architecture

```text
local folder (plain)  <== bisync ==>  primary:  crypt(<remote>)/data     + /trash/<date>  + /lease/<host>
        |
        +---- sync (one-way) ---->   mirror N: crypt(<mirror>)/data     + /trash/<date>
```

- Crypt remote is defined by env on each rclone child (`RCLONE_CONFIG_MAGICDRIVE_<NAME>_TYPE=crypt`, `_REMOTE`,
  `_PASSWORD`, `_PASSWORD2`, `_FILENAME_ENCODING`); `rclone.conf` holds only the base remote and its token. Recovery
  without `magic`: `drive key export` prints a ready `[section]` for `rclone.conf`.
- Lease (C1): before bisync, `rclone lsf <crypt>:lease/`. A lease of another host younger than `lease_ttl` (10 min)
  = skip this run. Else `rclone touch lease/<host>`, list again; when another host is present, the smaller host name
  keeps the lease, the other deletes its file and skips. Delete the lease after the run. Not atomic on object
  storage: it narrows the window from minutes to one listing round trip. Stated as such.
- bisync flags: `--check-access --check-filename .magic-drive` **[U: flag name]**, `--resilient --recover --max-lock
  2m`, `--create-empty-src-dirs`, `--compare size,modtime`, `--conflict-resolve newer --conflict-loser pathname
  --conflict-suffix conflict-<host>-{DateOnly},conflict-remote-{DateOnly}`, `--max-delete <max_delete>` (default 25),
  `--backup-dir1 <trash_local>/<date> --backup-dir2 <crypt>:trash/<date>`, `--filters-file`, `--workdir
  <state>/bisync` **[U]**, `--transfers 4 --checkers 4` (Storage Box limit), plus `args`.
- Trash: local `$XDG_DATA_HOME/magic/drive/<name>/trash/<yyyy-mm-dd>/`, pruned after `trash_days` (30); remote
  trash pruned with `rclone delete --min-age` + `rmdirs`. Deleted and overwritten files land there on the side
  that lost them.
- Conflict UX: both copies stay; the older one is renamed with the suffix. `status` lists `*conflict-*` files and
  the notifier fires once per new one. Resolution = the user deletes or renames a file; no merge UI.
- Deletes: propagate both ways through trash. Cap hit or "all files changed" = run aborted, status `held`, notify;
  `drive once <name> --force` after a look at `--dry-run` output.
- Exit 7 / `.lst-err` = status `blocked`; never an automatic resync. `drive resync <name> --from local|remote|newer`
  prints the dry run, then asks `y/N` on a tty or needs `--yes`.
- First sync (`init`, C3): remote `data/` empty → push (`--resync-mode path1`); local missing or empty → pull
  (`path2`); both non-empty → refuse, exit 2, unless `--merge` (`--resync-mode newer`, dry run shown first).
  Local empty but remote not, on a drive that has state = `held` (unmounted disk), not a pull.
- Scheduling: `inotifywait` trigger, debounce 10 s, at least `min_gap` (60 s) between runs, full pass every
  `interval` (default 15 min), immediate re-run when events arrived during a run. No inotifywait = interval only.
- Limits stated in docs: one folder of documents and config, not `$HOME`; no owner/mode/xattr; sizes, modtimes and
  tree shape visible to the provider; case-insensitive remotes get `filename_encoding = base32`.

### 4.3 CLI and exit codes

```text
drive init <name> <local> <remote:path> [--mirror <remote:path>]… [--merge] [--no-encrypt] [--yes]   # S1
drive once [name…] [--dry-run] [--force] | status [name] | resync <name> --from local|remote|newer [--yes]
drive key export <name> | key import <name>          # import reads stdin; export refuses a non-tty stdout without --yes
drive run [name…] | install [name…] [--force] | uninstall [name…]                                    # S2
drive trash <name> [--prune] | check <name>          # S3; check = rclone cryptcheck
```

Exit: 0 ok; 1 error (rclone failure, version floor); 2 usage or refused init; 3 key locked (ee); 4 drive `blocked`,
`held` or `needs resync`. `status` is jsonl unless stdout is a tty (as `slack`). stdout = data only.

### 4.4 Config and state

```toml
# $XDG_CONFIG_HOME/magic/drive.toml (written by `drive init`, never overwritten)
[[drive]]
name = "docs" # [a-z0-9_]+, also the ee file `drive-docs`
local = "~/Drive"
remote = "box:drive/docs" # plain rclone remote; magic wraps it in crypt
mirrors = ["b2:my-bucket/docs"]
encrypt = true # false = no crypt, one warning per run
interval = "15m"
mirror_interval = "1h"
max_delete = 25 # percent
trash_days = 30
name_encoding = "base32" # base64 only on case-sensitive remotes
exclude = ["*.partial", "*~", ".~lock.*#", ".DS_Store"]
args = [] # extra rclone flags
```

State `$XDG_STATE_HOME/magic/drive/<name>.json` (atomic write): last run time, exit code, status
(`ok|held|blocked|needs resync`), filters sha256, last mirror run, known conflict files, key-exported flag;
`<name>/bisync/` = rclone workdir. Unit `magic-drive@.service` (`ExecStart=<exe> drive run %i`).

### 4.5 Scope

| Slice | Content                                                                                                                                                                                                                        |
| ----- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| S1    | config, key (ee file, obscure, env), version floor, `init` (three cases), `once`, lease, trash dirs, filters hash, `status`, `resync`, `key export/import`, doctor lines (rclone, inotifywait, watch limit vs directory count) |
| S2    | `run` loop (shared with `sync`), re-run on queued events, notify, conflict listing, `install`/`uninstall`                                                                                                                      |
| S3    | mirrors, trash prune, `check`                                                                                                                                                                                                  |
| Later | restic engine in `backup`; `rcd` progress; synced ignore file; Koofr recipe; read-only mount; own engine (option D) when bisync limits bite                                                                                    |

Tests: pure `plan` (argv + env per case), `config`, `init` case table, lease decision, status from exit code and
listing files; integration with real rclone on local-path remotes behind crypt (two "machines" = two local dirs and
two workdirs), skipped when rclone < 1.76 is absent; CI installs rclone. Unverifiable here: real providers, modtime
precision per backend, two real machines, systemd.

## 5. Providers ranked

Ciphertext only, so price, egress, minimums, modtime and backend maturity decide.

| Rank | Provider                        | Role                     | Why                                                                                                              | Caveat                                                                                |
| ---- | ------------------------------- | ------------------------ | ---------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------- |
| 1    | **Hetzner Storage Box BX11**    | **Default primary**      | €3.20 for 1 TB flat, free traffic, no request fees (polling is free), EU company, 10 snapshots = extra history   | 10 connections; sftp listing slow on deep trees; fixed size                           |
| 2    | **Backblaze B2**                | **Default mirror**       | $6.95/TB pay per use (200 GB ≈ $1.40), egress free to 3×, native backend with modtime, other company and country | Region fixed at account creation (pick EU Central); object lock **[U]**               |
| 3    | Hetzner Object Storage          | Primary for S3 users     | €6.49 flat incl. 1 TB, versioning + object lock                                                                  | 64 KB minimum object; same company as rank 1, so not its mirror                       |
| 4    | iDrive e2                       | Mirror at ≥ 1 TB         | $6/TB, egress free to 3×                                                                                         | 1 TB minimum; EU region **[U]**                                                       |
| 5    | Koofr                           | Consumer drive           | Settable modtime, EU, Tier 2 backend                                                                             | €10/mo per TB; versions **[U]**                                                       |
| 6    | pCloud (EU)                     | Consumer drive, lifetime | $499 once for 2 TB, 30-day history, Tier 1                                                                       | Modtime only by re-upload                                                             |
| 7    | Storj, Filen                    | Works                    |                                                                                                                  | Storj: paid egress, $5 minimum, no hashes; Filen: young backend, double encryption    |
| 8    | Dropbox, Google Drive, OneDrive | Works, with caveats      | Already paid for by many                                                                                         | Own client id; throttling; Dropbox modtime by re-upload; OneDrive report in section 1 |
| no   | Wasabi, R2, AWS S3, Proton      | Not recommended          |                                                                                                                  | 90-day rule; $18.50/TB; egress; Tier 4 backend without modtime                        |

Default recommendation: Storage Box BX11 as primary + B2 (EU Central) as mirror: two companies, two jurisdictions,
about €4.50 per month at 200 GB, both later usable as restic repositories.

## 6. Input for round 3

Open, to settle by a spike before code (needs rclone ≥ 1.76 on the machine): `rclone obscure -` reads stdin; env-only
crypt remote works with bisync, including `--backup-dir2` on it; `--check-filename` and `--workdir` names; conflict
file name produced by `pathname` + two suffixes; resync behaviour with deletes; exit codes for cap hit vs critical;
bisync run time on 10k and 100k files over crypt on a local path.

## Sources

Round-1 list, plus: <https://rclone.org/docs/> (env config, config encryption), <https://rclone.org/sftp/>,
<https://rclone.org/pcloud/>, <https://rclone.org/koofr/>, <https://rclone.org/filen/>, <https://rclone.org/onedrive/>,
<https://forum.rclone.org/t/rclone-bisync-erases-onedrive-remote-even-the-rclone-test-file/53557>,
<https://forum.rclone.org/t/bisync-does-not-copy-the-winner-file-to-the-loser-site/53768>,
<https://www.backblaze.com/docs/cloud-storage-data-regions>, <https://proton.me/support/proton-plans>,
<https://man.archlinux.org/man/inotifywait.1>.
