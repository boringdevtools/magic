# drive, round 1: study

Scope: options, providers, risks for a Dropbox-like client in `magic`. Each option has a recommendation; round 2
decides, round 3 plans. Marks: **[V]** read on the cited page on 2026-12-11 (by research subagents); **[U]** from
memory, a search snippet or a third party, not verified. Nothing here was run: no rclone call, no provider account.

## 1. Problem

Goal: a proper system backup. Favorite shape: a local plain folder synced **bidirectionally** with one or **more**
remotes; remotes hold ciphertext only, by default. rclone is the expected engine.

Requirements: (R1) two-way sync, several machines; (R2) N remotes per folder; (R3) client-side encryption by
default, names included; (R4) near-real-time local change pickup, bounded remote polling; (R5) no silent data loss:
conflicts keep both copies, deletes are capped; (R6) one key story, shared with `ee`; (R7) recovery possible with
stock tools (rclone alone) when `magic` is gone.

Constraints from this repo **[V]**:

- External tools run as processes (`rclone`, `7za`, `op`, `inotifywait`); no C libraries (musl targets), no new
  crates unless unavoidable. This rules out librclone (cgo shared library).
- `sync` (`sy`) already has: `sync.toml` `[[job]]`, rclone `sync|copy|bisync` or rsync, `inotifywait` loop, one
  thread per job, `magic-sync@.service`. It is one-way in intent; bisync there is a pass-through, without crypt,
  conflict policy, state checks or multi-remote. rclone paths are untested.
- `backup` (`bk`): 7za zip + optional `rclone copy`, prune to `keep`. Archive, not sync, no dedup.
- `ee`: one 32-byte master key (`EEK1…`), chain keyring → file → env → OS keyring → `key_cmd` → passphrase slot;
  age scrypt; optional 1Password sync of ciphertext. Exit codes 3 locked, 4 integrity.

## 2. Sync and backup are different jobs

| Property                      | Two-way sync                | Snapshot backup (restic/kopia/borg) |
| ----------------------------- | --------------------------- | ----------------------------------- |
| Deletes, ransomware, bad edit | Propagate to every remote   | Old snapshots stay                  |
| History                       | None (or provider versions) | Yes, deduplicated                   |
| Second machine, phone, web    | Yes                         | No (explicit restore)               |
| Restore one file              | It is already there         | `restore`/`mount`                   |
| Immutability                  | No                          | Append-only / object lock           |

A synced folder is not a backup. "Proper system backup" needs a snapshot tool as well. Recommendation: `drive` =
sync; a later `backup` engine option (restic) = history. Round 2 decides whether both are in scope.

## 3. Engine options

| Option                              | What it gives                                                                                                                                                                                             | Problems                                                                                                                                                                           | Verdict                     |
| ----------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------- |
| rclone bisync + crypt               | Stable since v1.71 (2025-08), latest rclone 1.76.1 **[V]**. Listings per path pair, lock file, `--max-delete` (50%), `--check-access`, `--resilient`, `--recover`, conflict flags, exit 7 = resync needed | Two paths only; crypt has no hashes (size + modtime compare); empty dirs need a flag; critical error blocks the pair until `--resync`; `--resync` cannot propagate deletes **[V]** | Base of the design          |
| rclone mount / VFS cache `full`     | Files on demand, write-back after 5 s, pending uploads resume **[V]**                                                                                                                                     | No full local copy, no conflict model, last writer wins; offline reads of uncached files fail **[U]**                                                                              | No (maybe later, read-only) |
| Own engine on `rclone rcd`          | `sync/bisync`, `sync/copy`, `_async` jobs, `core/stats` progress, `operations/*` **[V]**                                                                                                                  | rc = shell-equivalent access, auth required since 1.74, CVE-2026-49980 history **[V]**; a daemon to supervise; own state database = the hard part of sync                          | Later, for progress only    |
| librclone                           | Same rc calls in-process **[V]**                                                                                                                                                                          | cgo library, "experimental"; breaks static musl builds                                                                                                                             | No                          |
| Syncthing untrusted devices         | Real-time, block-level, names + tree encrypted **[V]**                                                                                                                                                    | Still beta; Syncthing must run on the remote: no object storage, no Drive/Dropbox **[V]**                                                                                          | No (own servers only)       |
| restic / kopia / borg               | Snapshots, dedup, encryption, prune; restic 0.20.0 has an rclone backend (`rclone:remote:path`) **[V]**; `restic copy` to a second repo **[U]**                                                           | Not sync (section 2); remote format is opaque                                                                                                                                      | Backup half only            |
| Cryptomator vault                   | Audited format, mobile apps                                                                                                                                                                               | No rclone backend found in 1.74 to 1.76 **[V, absence]**; needs a FUSE mount per vault                                                                                             | No                          |
| gocryptfs reverse + `rclone sync`   | Ciphertext view of a plain dir **[U]**                                                                                                                                                                    | One-way only, FUSE, leaks tree shape                                                                                                                                               | No                          |
| Seafile                             | Full Dropbox clone                                                                                                                                                                                        | Own server needed; encrypted libraries leak names/metadata **[U]**                                                                                                                 | No                          |
| Maestral, onedriver, Alto (Celeste) | Prior art for UX (Alto: re-checks a file is unchanged before overwrite, synced ignore file **[V]**)                                                                                                       | Single provider or GUI; engines not confirmed                                                                                                                                      | Borrow ideas                |

Recommendation: `magic` orchestrates stock `rclone bisync` on `crypt` remotes. `magic` owns: config, key delivery,
watch/debounce/schedule, per-pair health, conflict surfacing, doctor checks. rclone owns: transfer, listings, crypto.
R7 holds: the remote is a normal rclone crypt tree.

## 4. Encryption: rclone crypt

Facts **[V]**: XSalsa20-Poly1305, 64 KiB chunks, 24-byte nonce header; names via EME (AES-256), deterministic;
`directory_name_encryption` default on; key = scrypt(password, salt = `password2`), N = 16384; `rclone obscure` is
reversible, not encryption; `--download-hash` exists for hash compare on crypt; `rclone cryptcheck` verifies.

| Leak / gap                                                  | Consequence                                          | Mitigation                                                       |
| ----------------------------------------------------------- | ---------------------------------------------------- | ---------------------------------------------------------------- |
| File sizes (± 16 B per chunk), count, tree                  | Provider can fingerprint known file sets             | Accept; document. Padding is not available                       |
| Modtimes in clear                                           | Activity pattern visible                             | Accept (bisync needs modtime)                                    |
| Equal name → equal ciphertext name                          | Rename/move patterns visible                         | Accept                                                           |
| No hash, no cross-file integrity, no rollback protection    | Provider can serve an old file version or drop files | Periodic `cryptcheck`; restic snapshots for history              |
| Name limit ~143 chars (standard, base32)                    | Long names fail                                      | `filename_encoding` base64/base32768 per backend; lint in doctor |
| Case-insensitive remotes (Dropbox, OneDrive, pCloud, Koofr) | base64 names collide                                 | base32 there                                                     |

### Keys

| Option                                                                                         | Pros                                                                                     | Cons                                                                              |
| ---------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------- |
| A. Derive crypt `password` + `password2` from the ee master key (HKDF-SHA256, label per drive) | One secret to back up; nothing secret on disk; ee chain, keyring cache and exit 3 reused | Rotating the ee key = re-upload; recovery without `magic` needs an export command |
| B. Random crypt passwords stored as an ee store file (`drive-<name>`)                          | Independent of ee rotation; syncs to 1Password with ee                                   | Still needs the ee key; one more file                                             |
| C. Plain `rclone.conf` with obscured passwords                                                 | Zero work                                                                                | Password readable by any process of the user; violates R6                         |

Recommendation: B, with `magic drive key export` printing the two rclone values (R7). Passing them to rclone: env
`RCLONE_CONFIG_<REMOTE>_PASSWORD`/`_PASSWORD2` (obscured) on the child only **[U: exact variable form]**; the base
remote's provider token stays in `rclone.conf` (optionally encrypted with `RCLONE_CONFIG_PASS` /
`--password-command` **[U]**). HKDF needs a crate (`hkdf`) or reuse of `sha2`; B needs none.

## 5. Topology for several remotes

| Topology                                                        | How                                                           | Pros                                                                               | Cons                                                                                                                                |
| --------------------------------------------------------------- | ------------------------------------------------------------- | ---------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| Star: local hub, one bisync per remote                          | N pairs, run serially per folder                              | Every remote is a full two-way peer                                                | A change on remote A reaches B in two steps; each pair resolves conflicts alone, loser copies spread as files; N listings per cycle |
| Primary + mirrors: bisync with one, `rclone sync` to the others | 1 pair + N−1 one-way jobs (remote → remote or local → remote) | Simple state; mirrors are cheap redundancy; only one remote must be good at bisync | Mirrors are not writable; a bad sync copies damage; mirror lags                                                                     |
| rclone `union`                                                  | One virtual remote                                            | One pair                                                                           | Not a replica set (policy-based writes); bisync on union unverified                                                                 |

Recommendation: primary + mirrors as the default (`role = "primary" | "mirror"`), star as an opt-in per remote
(`role = "peer"`). Other machines sync with the primary. Mirrors use `--backup-dir` or provider versioning so a bad
sync is reversible.

## 6. Change detection and scheduling

- Local: inotify is per directory, limited by `fs.inotify.max_user_watches`, overflow = `IN_Q_OVERFLOW` → full
  rescan **[V]**. fanotify without CAP_SYS_ADMIN allows inode marks only, so no gain **[V]**. Existing code uses
  `inotifywait -r --timeout`; the Rust `notify` crate would be a new dependency.
- Remote: no reliable per-backend change feed in rclone for bisync **[V, absence]**; poll = run bisync every
  `interval`. Cost on object storage = one listing (Class C/B requests), see section 7.
- Practice (Syncthing **[V]**): batch ~10 s, delay deletes longer, keep a periodic full pass.
- bisync sees a file changed during a run only on the next run **[V]**: after each run, re-run when events arrived
  meanwhile (the current `sync` loop loses these until the next event).

Recommendation: keep `inotifywait` + debounce (10 s) + interval (default 5 min) + immediate re-run on queued events;
doctor warns on low watch limits.

## 7. Conflicts and safety

bisync **[V]**: conflict = changed on both sides and different. `--conflict-resolve none|newer|older|larger|…`,
`--conflict-loser num|pathname|delete`, `--conflict-suffix` with date tokens. Safety: `--max-delete` (default 50%),
`--check-access` (`RCLONE_TEST` files), abort when every file changed, lock file with `--max-lock`, exit 7 +
`.lst-err` listings = pair blocked until `--resync`.

Recommendation (defaults): `--conflict-resolve newer --conflict-loser pathname --conflict-suffix
conflict-{DateOnly}-<host>` (both copies kept, Dropbox-like name), `--max-delete 10`, `--check-access`, `--resilient
--recover --max-lock 2m`, `--create-empty-src-dirs`, `--compare size,modtime`. First run and exit 7 never resync
automatically: `magic drive resync <name>` is explicit and shows a dry run. `drive status` lists conflict files and
blocked pairs; notify on both (as `sync` does).

Open risks: bisync on crypt + each provider untested here; modtime precision differs per backend (Dropbox sets
modtime by re-upload, Proton cannot set it) → false conflicts; two machines running at once rely on the remote lock
file only.

## 8. Providers

Prices are list prices excluding VAT. "bisync fit" = modtime settable + listing cheap + rclone tier.

### Object storage and servers

| Provider                     | Price per TB-month                                   | Egress                                   | Minimums                                    | EU region / company                        | Versions / lock                     | rclone                                        | bisync fit                              |
| ---------------------------- | ---------------------------------------------------- | ---------------------------------------- | ------------------------------------------- | ------------------------------------------ | ----------------------------------- | --------------------------------------------- | --------------------------------------- |
| Hetzner Storage Box          | BX11 1 TB €3.20; BX21 5 TB €10.90 (€2.18/TB) **[V]** | Free **[V]**                             | Fixed box size                              | DE/FI, German company **[V]**              | 10 to 40 snapshots, no lock **[V]** | `sftp`; hashes if shell commands work **[U]** | Good                                    |
| Backblaze B2                 | $6.95 **[V]**                                        | Free to 3× stored, then $0.01/GB **[V]** | None                                        | Amsterdam; US company **[V]**              | Versions + object lock **[U]**      | `b2` native, SHA1, modtime **[V]**            | Good                                    |
| iDrive e2                    | $6 **[V]**                                           | Free to 3× stored **[V]**                | 1 TB billing minimum **[V]**                | EU regions **[U]**; US company             | Both stated **[V]**                 | `s3` **[U]**                                  | Good                                    |
| Hetzner Object Storage       | €6.49 base incl. 1 TB + 1 TB egress **[V]**          | ~€1/TB beyond **[U]**                    | 64 KB min object **[V]**                    | DE/FI, German company **[V]**              | **[U]**                             | `s3`                                          | Good                                    |
| Storj                        | $7 **[V]**                                           | $7/TB **[V]**                            | $5/month, 30 days, 50 KB min object **[V]** | **[U]**; US company                        | **[U]**                             | `storj` native, no hashes **[V]**             | Fair                                    |
| Wasabi                       | $7.99 **[V]**                                        | Free **[V]**                             | 1 TB and 90 days **[V]**                    | AMS/FRA/LON/PAR/MIL; US company **[V]**    | Object lock **[V]**                 | `s3` **[U]**                                  | Poor (90-day rule punishes churn)       |
| Cloudflare R2                | $18.50 new ($15 existing until 2027-03-15) **[V]**   | Free **[V]**                             | None; Class A $4.50/M, B $0.36/M **[V]**    | EU jurisdiction option **[U]**; US company | **[U]**                             | `s3`                                          | Fair (price)                            |
| AWS S3 Standard / Glacier IR | ~$23 / ~$4 **[U]**                                   | ~$0.09/GB **[U]**                        | Glacier IR 90 days, 128 KB                  | FRA/IRL; US company                        | Versions + object lock **[U]**      | `s3` reference backend                        | Poor (egress); Glacier IR = backup only |
| Own server (SFTP)            | Hardware                                             | Own uplink                               | n/a                                         | Own choice                                 | ZFS/btrfs snapshots                 | `sftp`                                        | Good                                    |

### Consumer drives

| Provider     | ~2 TB price                                 | Company / data           | Native E2E          | Versions / trash        | rclone **[V]**                                                        | bisync fit         |
| ------------ | ------------------------------------------- | ------------------------ | ------------------- | ----------------------- | --------------------------------------------------------------------- | ------------------ |
| pCloud       | $99.99/yr; lifetime ~$399 to $499 **[V/U]** | Swiss; EU region option  | Paid add-on         | 30 days                 | Tier 1, modtime, SHA1/SHA256 (EU), change polling                     | Good               |
| Koofr        | 1 TB €10/mo, 2.5 TB €20/mo **[V]**          | Slovenia; DCs in Germany | Vault (client-side) | **[U]**                 | Tier 2, modtime, MD5                                                  | Good               |
| Filen        | €89.99/yr **[U]**                           | Germany                  | Yes                 | **[U]**                 | Tier 1 since 1.73, modtime, BLAKE3 (crypt on top = double encryption) | Fair (new backend) |
| Dropbox      | $9.99 to $11.99/mo **[U: conflict]**        | US                       | No (Plus)           | 30 days                 | Tier 1, modtime only by re-upload, content hash, batch mode           | Fair               |
| Google Drive | $9.99/mo **[U]**                            | US                       | No                  | 30 days **[U]**         | Tier 1, modtime, MD5; ~750 GiB/day upload; own client_id needed       | Fair               |
| OneDrive     | 1 TB $9.99/mo (no 2 TB) **[U]**             | US                       | No                  | Versions count on quota | Tier 1, QuickXorHash, throttling; rclone ≥ 1.76 before 2027-04-01     | Fair               |
| Proton Drive | Duo 2 TB $19.99/mo **[V]**                  | Switzerland              | Yes                 | 200 versions            | Tier 4 beta, cannot set modtime, single-client cache                  | No                 |

Reading: for ciphertext-only storage the provider's own E2E and jurisdiction matter less; price, egress, minimums,
modtime support and backend maturity matter more.

Recommendation (shortlist for round 2):

1. Primary: Hetzner Storage Box (cheapest, EU, free traffic, snapshots = cheap history, also takes restic/borg).
2. Mirror on a second company and continent of control: Backblaze B2 (EU region, object lock for restic) or
   iDrive e2 at ≥ 1 TB.
3. Consumer-drive users: pCloud EU or Koofr. Document Dropbox/Google Drive/OneDrive as "works, with caveats".
   Proton Drive: unsupported until its backend leaves beta.

## 9. Proposed shape (input for round 2)

- New tool `drive` (alias `dr`), `cmd/drive.rs` + `drive/{config,plan,key,state}.rs`; reuses `sync`'s watcher and
  unit code where possible. Alternative: extend `sync` jobs with `crypt`/`remotes` keys (less surface, but `sync`
  is documented as one-way).
- Config `$XDG_CONFIG_HOME/magic/drive.toml`: `[[drive]] name, local, interval`, `[[drive.remote]] rclone =
  "hetzner:drive", role, encrypt = true`. State `$XDG_STATE_HOME/magic/drive/` (last run, exit code, conflicts).
- Commands: `init` (creates the key file, writes the template, first `--resync` after a dry run), `run`, `once`,
  `status`, `resync`, `check` (`cryptcheck`), `key export`, `install` (systemd unit), doctor lines.
- Backup half: `backup` gains `engine = "restic"` on the same remotes, or stays as is; out of `drive`.

## 10. Questions for round 2

1. One tool or two: `drive` (sync) only, or also restic-based history now?
2. Key: option B (ee store file) or A (derived)?
3. Default topology: primary + mirrors, or star?
4. New tool `drive` or extension of `sync`?
5. Mirror direction: local → mirror (needs the machine on) or primary → mirror (remote to remote, egress cost)?
6. Minimum rclone version: 1.71 (bisync stable) or 1.76 (bisync `--max-delete` fixes, OneDrive)?
7. Selective sync / ignore file (`--filters-file` change forces `--resync` **[V]**): in v1 or later?
8. Which providers get a tested recipe in the docs (proposal: Storage Box, B2, pCloud)?

## Sources

rclone: <https://rclone.org/bisync/>, <https://rclone.org/commands/rclone_bisync/>, <https://rclone.org/crypt/>,
<https://rclone.org/commands/rclone_mount/>, <https://rclone.org/rc/>, <https://rclone.org/changelog/>,
<https://rclone.org/overview/>, <https://github.com/rclone/rclone/tree/master/librclone>,
<https://forum.rclone.org/t/rclone-v1-71-0-release/52322>; backends: `/pcloud/`, `/dropbox/`, `/drive/`,
`/onedrive/`, `/protondrive/`, `/filen/`, `/koofr/` on rclone.org.

Other engines: <https://docs.syncthing.net/users/untrusted.html>, <https://docs.syncthing.net/users/syncing.html>,
<https://github.com/restic/restic/releases>, <https://restic.readthedocs.io/en/stable/030_preparing_a_new_repo.html>,
<https://github.com/kopia/kopia/releases>, <https://github.com/borgbackup/borg/releases>,
<https://docs.cryptomator.org/security/architecture/>, <https://nuetzlich.net/gocryptfs/>,
<https://github.com/hwittenborn/celeste>.

Linux: <https://man7.org/linux/man-pages/man7/inotify.7.html>,
<https://man7.org/linux/man-pages/man7/fanotify.7.html>, <https://github.com/notify-rs/notify>.

Providers: <https://www.backblaze.com/cloud-storage/pricing>, <https://developers.cloudflare.com/r2/pricing/>,
<https://wasabi.com/pricing>, <https://www.idrive.com/e2/pricing>, <https://aws.amazon.com/s3/pricing/>,
<https://www.storj.io/pricing>, <https://www.hetzner.com/storage/storage-box/>,
<https://www.hetzner.com/storage/object-storage/>, <https://www.pcloud.com/cloud-storage-pricing-plans.html>,
<https://www.dropbox.com/plans>, <https://one.google.com/about/plans>, <https://proton.me/drive/pricing>,
<https://koofr.eu/pricing/>, <https://cdn.filen.io/whitepaper.pdf>.
