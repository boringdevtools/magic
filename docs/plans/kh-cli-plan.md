# kh: kaihuman CLI, analysis and implementation plan

Status: T0 done (seams frozen, see "T0 seams"); waves 1+ open. Reference: `docs/plans/kh-ref/` (read-only, deleted in the last task).
Sources read: `packages/formats/src` (all modules), `apps/console/src` (routes, lib, business lib), `apps/cli/src` (old TUI), `doc/features.md`, `palette-0-kaihuman-inventory.md`, `crates/palette-kaihuman`.
`packages/core` and `packages/ui` were added to the reference later; T0 resolved the gaps from them (section 9).

## 1. Decisions

1. **Two crates, one implementation.** Library stays `crates/palette-kaihuman` (no rename, no move: 15k lines, another session works next to it). It gets three new layers: `formats/*` (pure ports), `store/` (backends), `ops/` (use cases: one function per UI action, `(&dyn Store, input) -> Result<Outcome, KhError>`). New crate `crates/kh` = binary `kh` only: args, output, exit codes. No logic in `kh`.
2. **Binary name `kh`**, package `kh`. No clash with the old `kaihuman` TUI. No argv0 alias in `magic`, no `magic kh` subcommand (keeps `magic` small).
3. **No TUI, no prompts by default.** A destructive command needs `--yes` when stdin is not a tty; on a tty it asks `y/N`.
4. **Storage: `Store` trait, two backends** (section 3). GitHub API is the default (same data path as the console and palette). A local clone is the offline mode.
5. **Agent-first output** (section 4): jsonl when stdout is not a tty, stable exit codes, errors as JSON on stderr.
6. **Shape `kh <noun> <verb>`** with clap derive (already in `Cargo.lock`). Every noun has `list`; every write prints one result object.
7. **Palette reuse:** the plugin's `modes/*` call `ops::*` in process (no `kh` child process). After lane F no mode builds file content itself.
8. **Write rule:** an op is a pure `fn(old_content) -> new_content` plus a path. On a sha conflict the store re-reads and re-applies it once, then exit 4. This replaces the console's merge dialog for all `kh` commands. The structural 3-way merge (`merge.ts`) is needed only for `kh file put --base`, phase 3.
9. **Multi-file actions = one commit** through the git data API (`blobs -> trees -> commits -> PATCH ref`, `force:false`, expected head). New in `gh/client.rs`. Local backend: write files, optional `git commit`.
10. **Phases:** P1 = every UI action on non-business files + search. P2 = business daily actions + check. P3 = heavy items (e-invoice, share links, sheet eval, merge, `.enc`). All listed; nothing silently dropped (section 8).

## 2. Crate layout and file ownership

```text
crates/kh/                         NEW (this plan owns all of it)
  Cargo.toml package.json turbo.json AGENTS.md
  src/main.rs                      parse, pick store, run, map error -> exit code
  src/cli.rs                       clap root: global flags + enum Noun (frozen after T0)
  src/out.rs                       tty table / jsonl / error JSON
  src/cmd/<noun>.rs                one file per noun (args enum + run), stubs after T0
  tests/it/{main,harness}.rs       runs the real binary against fake GitHub + temp clone
  tests/it/<noun>.rs
crates/palette-kaihuman/src/
  error.rs                         NEW KhError {Usage, Auth, Conflict, NotFound, Invalid, Net, Other}
  store/{mod,gh,local,mem}.rs      NEW trait Store, GitHub, local clone, in-memory (tests)
  ops/{mod,<area>.rs}              NEW, module list frozen after T0
  search.rs                        NEW
  formats/<new>.rs                 NEW ports (list in section 5), mod list frozen after T0
  formats/business/*               extend (lane D)
  gh/client.rs                     extend: commit_files, blob, head_sha, tree with shas (T0 only)
  modes/*.rs, cli.rs               touched only in lane F
  tests/it/fake_github.rs          extend: git data endpoints (T0 only)
```

Not touched by this plan: `crates/magic-palette/**`, `crates/palette-core/**`, `crates/magic/**`, `palette-kaihuman/src/{plugin.rs,braindump/**,native_host.rs,auth/**}` (the editor session may need `braindump/editor.rs`). Shared files, edited once in T0 only: root `Cargo.lock`, `palette-kaihuman/Cargo.toml`, `src/lib.rs`, `formats/mod.rs`. `docs/agents/project.md` and `docs/agents/index.md`: lane F only.

### Dependencies (one commit in T0: `chore: kh deps`)

| crate           | where            | why                              | in lock today |
| --------------- | ---------------- | -------------------------------- | ------------- |
| clap 4 (derive) | kh               | args                             | yes 4.6.10    |
| regex 1         | palette-kaihuman | `search --regex`                 | yes           |
| aes-gcm 0.10    | palette-kaihuman | share blobs, later `.enc`        | yes           |
| pbkdf2 0.12     | palette-kaihuman | `.enc` (P3; format confirmed, 9) | yes           |
| quick-xml 0.41  | palette-kaihuman | RSS feed parse                   | yes           |
| crc32fast 1     | palette-kaihuman | store-only zip (year export)     | yes           |
| tempfile (dev)  | kh               | tests                            | yes           |

Already used and reused: ureq, serde, serde_json, yaml-rust2, jiff, sha2, base64, getrandom, toml. No new version enters the lock; T0 still commits `Cargo.lock` once (new package `kh`). No `zip`, no `rayon` (std threads), no PDF crate, no async.

## 3. Storage model

```rust
pub trait Store {
    fn tree(&self) -> Result<Vec<Entry>, KhError>;                 // path, blob sha, size
    fn read(&self, path: &str) -> Result<Option<File>, KhError>;   // bytes + sha
    fn commit(&self, changes: &[Change], message: &str) -> Result<Commit, KhError>; // Put(bytes) | Delete
    fn edit(&self, path: &str, message: &str, f: &dyn Fn(Option<&[u8]>) -> Result<Vec<u8>, KhError>) -> Result<Commit, KhError>;
}
```

- **Backend choice** (first match): `--dir <path>` / `KH_DIR`; `--repo owner/name` / `KH_REPO`; cwd inside a git work tree that has `.kh/` -> local; else the current repo of `$XDG_CONFIG_HOME/kaihuman/palette.json` -> GitHub. `kh status` prints the choice.
- **GitHub backend:** one file = contents PUT with sha (create: no sha). More than one file, a rename, or a delete + write = git data commit with expected head; conflict = rebuild from fresh state, retry once, then `Conflict`. Default branch only (as the console). Reads go through a blob cache `$XDG_CACHE_HOME/kaihuman/kh/blobs/<sha>` (content-addressed, never stale); the tree is one call per command, ETag cached.
- **Local backend:** plain files under the work tree root. No git call unless `--commit` or `KH_COMMIT=1`: then `git add <paths>` + `git commit -m <message>` (hardened argv, as `teach/git.rs` does). Never pulls, never pushes. `tree` = walk, skipping `.git`; sha = git blob sha computed in process.
- **Auth:** reuse `auth::token` (env `KAIHUMAN_GITHUB_TOKEN` > keyring) and `auth::login`. `kh auth login [--paste] [--repo]`, `logout`, `status`. `KAIHUMAN_GITHUB_API` override stays (tests).
- **Offline:** GitHub backend offline = exit 1 with code `net`. Offline work = local backend. The old CLI's spool (capture, ideas) is deferred (section 8).
- **Write allowlist:** `gh/paths.rs` guards stay for the palette. `kh` may write any path except: issued business files (frozen: `invoices/**`, `offers/**` yaml/pdf/xml/sha256) unless the op is `issue`; `.git/**`; `.github/workflows/**` (token has no `workflow` scope).
- **Commit messages:** same texts as the console where the reference shows them (`note: add "<title>"`, `business: issue <no> for <client>`); else `kh: <noun> <verb> <target>`. `--message` overrides.

## 4. Output and exit codes

- Global flags: `--repo`, `--dir`, `--json` (force jsonl), `--plain` (force table, no colour), `--dry-run` (print the changes, write nothing), `--yes`, `--commit`, `--message`, `-q`.
- stdout not a tty or `--json`: one JSON object per line. Lists: one object per item, always with `kind`, `path`, and `id` where the format has one. Writes: `{"ok":true,"action":"todo.add","path":…,"id":…,"commit":…}`.
- tty: aligned table, no colour codes when `NO_COLOR`.
- Errors: stderr. Not a tty: `{"error":{"code":"conflict","message":"…"}}`.
- Exit: `0` ok, `1` error (also `net`), `2` usage, `3` auth (no token, 401/403), `4` conflict, `5` not found, `6` invalid (validation, `check` with errors). 0 to 4 match magic `slack`/`teach` use; 5 and 6 are new. Note: the old `kaihuman todo` used 3 = not found, 4 = conflict; `kh` does not keep 3.
- Stable ids for agents: todo `::id::` (`kh todo assign-ids` adds missing ones in one commit); idea slug; business ULID / number; list items of JSON kinds by `id` field, CSV kinds by row key (date).
- `kh help --agent` prints a compact command list (one line per command); `kh skills install [--dir]` writes `kh` SKILL.md to `~/.claude/skills` and `~/.agents/skills`.

## 5. UI capability -> command map

Rust status: **P** ported in `palette-kaihuman`, **p** partly, **N** to port. LOC = TS source / test to port.

### 5.1 Files, search, repo (console `/`, `/files`, `/new`, SearchModal)

| UI action                                     | command                                                                                       | format / status                                  |
| --------------------------------------------- | --------------------------------------------------------------------------------------------- | ------------------------------------------------ |
| select repo, deep link                        | `kh repo list`, `kh repo use <o/n>`, `kh repo current`, `kh status`                           | config **P**                                     |
| file tree                                     | `kh file list [prefix] [--kind K]`, `kh file kinds`                                           | kind table by suffix **N** (small)               |
| open file / view source                       | `kh file cat <path>`, `kh file url <path>` (console link)                                     | **P**                                            |
| new file (each kind, with its empty template) | `kh file new <path> [--kind K]`                                                               | templates **N**                                  |
| edit in editor, save                          | `kh file put <path> [--stdin\|--from f] [--sha S]`, `kh file edit <path>` (`$EDITOR`, tty)    | conflict = exit 4                                |
| rename, move, rename folder, delete           | `kh file mv <a> <b>`, `kh file mvdir <a> <b>`, `kh file rm <path>`                            | one commit; fixes dashboard config entries       |
| dashboards, tiles, recent files               | `kh dash list\|add\|rename\|rm\|move`, `kh dash tile add\|rm\|move\|mobile`, `kh dash recent` | `.kh/.dashboard.config.json` **N**               |
| navbar config                                 | `kh navbar show\|set <ids…>`                                                                  | key `navbar` in `.kh/.dashboard.config.json` (9) |
| global search: filenames + contents           | `kh search <q> [--kind K] [--name] [--regex] [--limit N] [--remote]`                          | section 6 **N**                                  |
| quick note                                    | `kh note add <text>` (prepends `- YYYY-MM-DD text` to `<app>/dump.md`), `kh note list`        | **P** (`with_lines`)                             |

### 5.2 Todos (`/board`, `/stream`, `/tasks`, `/quick-todo`, `/analytics`, widget)

| UI action                                                 | command                                                                                                                                                                                     | status                                                           |
| --------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------- |
| lists / streams, colour, create list                      | `kh todo lists`, `kh todo list-new <name> [--color]`, `kh todo list-set <list> --color`                                                                                                     | todos **P**                                                      |
| views: Today, Next 7 days, Inbox, Completed, list, tag    | `kh todo list [--list L\|all] [--view today\|tomorrow\|week\|inbox\|done\|all] [--status] [--due] [--tag] [--scope all\|business\|personal] [--sort due\|list\|newest\|priority] [--limit]` | todo-views 117/113, task-board 178/126, todo-board 129/131 **N** |
| search all tasks                                          | `kh todo find <term>`                                                                                                                                                                       | taskSearch **N** (small)                                         |
| show                                                      | `kh todo show <id>`                                                                                                                                                                         | **P**                                                            |
| quick add (text, tags, due, list, priority, repeat, note) | `kh todo add <text…> [--list] [--due] [--tag]… [--priority] [--repeat] [--note] [--client C]`, `kh todo add --stdin` (NDJSON)                                                               | add **P**, client **P**                                          |
| mail-link prefill                                         | `kh todo add --link <url> …` (text becomes `[text](url)`)                                                                                                                                   | quick-todo-link **N** (small)                                    |
| edit text, due, priority, tags, repeat, status            | `kh todo update <id> [--text] [--due\|--no-due] [--priority\|--no-priority] [--add-tag] [--rm-tag] [--repeat\|--no-repeat] [--status]`                                                      | **p** (set_due only)                                             |
| reschedule presets                                        | `kh todo due <id> today\|tomorrow\|sat\|mon\|+2w\|+4w\|+12w\|none\|<date>`                                                                                                                  | reschedule 83/90 **N**                                           |
| complete (recurring -> next due + `::done::`), uncomplete | `kh todo done <id>`, `kh todo undone <id>`                                                                                                                                                  | repeat **P**, `completeTodo` **N**                               |
| move between files, reorder                               | `kh todo move <id> --to <list> [--before <id>]`                                                                                                                                             | move **P**; 2 files = one commit                                 |
| delete                                                    | `kh todo rm <id>`                                                                                                                                                                           | **N** (small)                                                    |
| milestones                                                | `kh todo milestone list\|add\|rm`                                                                                                                                                           | parser **P**, ops **N**                                          |
| analytics                                                 | `kh todo stats [--scope]`                                                                                                                                                                   | **N** (counts only)                                              |
| board overview config                                     | `kh todo overview show\|set`                                                                                                                                                                | board-overview 38/22 **N**                                       |
| assign ids, TickTick import                               | `kh todo assign-ids`, `kh todo import ticktick <csv> [--apply] [--include-done]`                                                                                                            | from old CLI `todos_ticktick.rs` (P3)                            |

### 5.3 Notes, knowledge, wiki, ideas, braindumps, libraries

| UI action                                               | command                                                                                                                                                     | status                                        |
| ------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------- |
| action log view, quick log                              | `kh log list [--file] [--tag] [--since] [--scope]`, `kh log add <text> [--tag]… [--file] [--client C]`                                                      | **P**                                         |
| quick knowledge / add note                              | `kh kb add [text…] [--title] [--tag]…` (stdin if no text) -> `.kh/raw/<ms>-<slug>.md`                                                                       | **P** (capture)                               |
| KB tabs Inbox / Wiki / Processed                        | `kh kb list raw\|wiki\|processed\|journal`, `kh kb cat <name>`                                                                                              | **N** (listing)                               |
| KB set-up / upgrade (skills, scaffold, CLAUDE.md part)  | `kh kb setup [--check]`                                                                                                                                     | `github-kb.ts` + `kb-skills.ts` **N**         |
| KB search index                                         | `kh kb find <q>` (reads `.kh/search.kb.json`, falls back to `kh search --kind wiki`)                                                                        | **N**                                         |
| wiki browse, wikilinks, backlinks, type, tag filter     | `kh wiki list [--tag] [--type]`, `kh wiki show <page>`, `kh wiki links <page>`, `kh wiki backlinks <page>`, `kh wiki resolve <target> [--from]`             | `wiki-links` **N** (tests exist)              |
| ideas overview, filters, sort                           | `kh idea list [--status] [--product] [--all] [--sort activity\|created\|title]`, `kh idea find <words…>`, `kh idea show <slug>`                             | **P**                                         |
| quick idea, log, challenge, status, dump, summary       | `kh idea new [text…] [--id] [--product] [--tag] [--by]`, `kh idea log\|challenge\|dump\|summary <slug> <text>`, `kh idea status <slug> <s> [--reason]`      | new/log **P**, rest **N**                     |
| paste `kh-idea` hand-off blocks                         | `kh idea import [--by]` (stdin)                                                                                                                             | **N** (old CLI `ideas_cli.rs`)                |
| braindumps (palette/extension)                          | `kh dump list\|show\|new\|rm <id>`, `kh dump promote <id>` (to idea)                                                                                        | **P** (remote file only, no local sync)       |
| prompts library                                         | `kh prompt list [--tag] [--file]`, `show <title>`, `add <title> [--tag] (--stdin\|<body>)`, `rm`                                                            | **P**, rm **N**                               |
| commands library                                        | `kh command list`, `show`, `fill <title> k=v…` (prints the command), `add`, `rm`. No `run`: agents run it themselves                                        | **P**, rm **N**                               |
| bookmarks: add, rename, relink, tags, pin, delete, sort | `kh bookmark list [--tag] [--sort used\|least\|new]`, `find <q>`, `add <url> [--title] [--tag]`, `update <id> …`, `pin\|unpin <id>`, `rm <id>`, `used <id>` | read **P**, writes **N**                      |
| palette settings widget                                 | `kh settings show`, `kh settings engine\|assistant\|tool add\|rm\|move …`, `kh settings check`                                                              | **P** read/serialize, edits **N**             |
| read it later                                           | `kh later list [--unread]`, `add <url> [--title]`, `read\|unread <id>`, `rm <id>`, `clear [--read]`                                                         | read-later 112/82 **N**                       |
| pinned tab groups, streams, status lights (extension)   | `kh streams list\|show`, `kh file cat` for the rest                                                                                                         | streams 477/504 **N** read-only in P1; ops P3 |

### 5.4 Data widgets (FileViewer by suffix)

| kind (suffix)                         | command                                                                                                                                 | TS src/test, status                                                                                   |
| ------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| habits `*.habit.csv`                  | `kh habit list`, `show <file>` (stats, streak), `check <file> [--date]`, `uncheck`                                                      | 162/23 **N**                                                                                          |
| events `*.events.csv`                 | `kh event list [--upcoming N]`, `add <name> --start [--end] [--type]`, `rm`                                                             | 147/20 **p**                                                                                          |
| time tracking `*.timetracking.csv`    | `kh time show <file> [--week]`, `start`, `stop`, `pause <min>`, `status`                                                                | 296/16 **N**                                                                                          |
| stocks `*.stocks.csv`                 | `kh stocks show <file> [--period]`, `add <value> [--invest]`, `forecast`                                                                | 531/70 **N**                                                                                          |
| consumption `*.consumption.csv`       | `kh consumption show <file> [--year]`, `add <col=val…>`, `col add\|rm`                                                                  | 541/93 **N**                                                                                          |
| budget, data-collection, any `*.csv`  | `kh csv show <file> [--filter] [--sort] [--page]`, `kh csv add <file> <cells…>`                                                         | csv 172/91 **N** (generic; the two widgets' own logic is in `packages/ui`, gap)                       |
| timezones `*.timezones.json`          | `kh tz list <file>`, `add <zone> [--label]`, `rm`, `now`                                                                                | 148/0 **N** (jiff tz)                                                                                 |
| rss `*.rss.json`                      | `kh rss list <file>`, `add <url>`, `rm`, `fetch [--unread]` (network), `read <key>`                                                     | 200/127 **N** (quick-xml)                                                                             |
| travel `YYYY.travel.json`             | `kh travel list`, `show <trip>`, `trip add\|update\|rm`, `step add\|update\|rm\|move`, `next`, `cost`                                   | 322/232 **N**                                                                                         |
| vacation `*.vacation.json`            | `kh vacation list <file> [--status] [--sort]`, `add\|update\|rm\|move`                                                                  | 189/122 **N**                                                                                         |
| sheet `*.sheet.csv` (+ `.sheet.json`) | P1: `kh sheet show <file> [--range]` (raw cells), `set <cell> <value>`, `row add\|rm`, `col add\|rm`, `format`. P3: `--eval` (formulas) | sheet ~2.0k/0.95k: csv-io, addr, meta, model in P1 (~580); parse/eval/functions/graph/shift/locale P3 |
| encrypted `*.enc`                     | P3: `kh file cat\|put` with `KH_PASSPHRASE` or tty prompt                                                                               | format known (9), `formats/enc.rs` (E2)                                                               |

### 5.5 Business (`/business/**`, `/clients/**`), P2 unless marked

Ported today: ids, money, totals, paths, records, validate, repo loader, yaml parse/stringify, numbering format/parse, capture, client todo/log, start timer. To port: `append_jsonl`/`replace_jsonl_lines`, `edit_yaml` (comment-keeping scalar edit, line patcher), `next_number`/`find_gaps`, actions (clients, stage, time, drafts, offers, credit, payments, expenses, contracts), `issue`, status, reminders, jurisdiction rules, vat, csv, year-export, documents, check, console `overview`/`attention`/forms parsing (`parseMoney`, `parseHours`).

| UI action                                            | command                                                                                                                                        |
| ---------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| enable business (private repo, 3 confirmations)      | `kh business enable --from profile.yaml --yes`                                                                                                 |
| dashboard, needs attention, retainers due, reminders | `kh business status`, `kh business attention`, `kh business reminders`                                                                         |
| profile, print settings                              | `kh business profile show`, `kh business profile print-set k=v…`                                                                               |
| clients, pipeline, stage                             | `kh client list [--stage]`, `show <slug>`, `new <slug> --name … `, `stage <slug> <stage>`, `todo\|log <slug> <text>`                           |
| projects, retainers                                  | `kh project list [--client]`, `new <client> <slug> [--rate] [--retainer…]`                                                                     |
| contracts (+ PDF)                                    | `kh contract list\|show\|save\|rm` (`--pdf file`, 10 MB)                                                                                       |
| log time, timer                                      | `kh btime add <client> <dur> [--project] [--date] [--note]`, `list [--unbilled]`, `timer start\|stop\|cancel\|status`                          |
| drafts                                               | `kh draft list\|show`, `save --from f.yaml`, `rm <id>`, `from-time <client>`, `from-retainer <project>`, `from-offer <no>`, `credit <invoice>` |
| issue (invoice, offer, credit note)                  | `kh draft issue <id> [--date] [--dry-run]` (prints number, totals, warnings; warnings need `--yes`)                                            |
| invoices list, status, open amounts                  | `kh invoice list [--year] [--status]`, `show <no>`, `kh offer list`, `kh offer decide <no> accepted\|declined`                                 |
| payments                                             | `kh payment add <invoice> <amount> [--date] [--method] [--ref]`, `list`                                                                        |
| expenses (+ receipt), VAT, CSV                       | `kh expense list\|show\|save\|rm` (`--receipt file`), `kh vat [--period]`, `kh business csv invoices\|payments\|expenses\|vat`                 |
| check (CI rule set)                                  | `kh business check [--base <sha>]` (exit 6 on errors; GitHub annotations with `--annotate`)                                                    |
| year export zip                                      | `kh business export <year> -o file.zip` (store-only zip + `SHA256SUMS`)                                                                        |
| documents `documents/<slug>.md`                      | `kh doc list\|new\|check <slug>` (resolve frontmatter). Rendering: dropped (8)                                                                 |
| e-invoice XRechnung UBL / CII                        | P3: `kh invoice xml <no> --format ubl\|cii [-o]`, `kh invoice gaps <no>`                                                                       |
| share links                                          | P3: `kh share create <no> [--expires]`, `list`, `revoke <id>\|--all`, `sync`                                                                   |
| issued PDF                                           | not generated by kaihuman either (external generator). `kh invoice attach <no> --pdf f` writes pdf + `.sha256` only when missing (P3)          |

## 6. Search

- One index for every kind: `search::scan(store, query, filter) -> Vec<Hit>`; `Hit {kind, path, line, id, title, text, score}`.
- Steps: tree (1 call) -> filename hits (basename, case-insensitive; prefix above substring, as `matchFilenames`) -> content hits over text blobs (suffix allowlist, size cap 1 MiB, skip `.enc`, binaries, issued pdf/xml).
- Kind-aware extraction: todos (item text + tags, id), ideas (title, summary, log), bookmarks (title, url, tags), prompts/commands (title, tags, body), action log entries, wiki (title, tags, body line), read-later, travel/vacation names, business clients; other files = line hits.
- Speed: blobs come from the content-addressed cache; first run fetches missing blobs with 8 threads (`GET /git/blobs/<sha>`), later runs fetch only changed blobs. Local backend reads the disk. Target: warm search over 2k files < 150 ms (test with `MemStore`, 2k synthetic files).
- `--remote` = GitHub code search (`/search/code`, existing `Client::search`), no blob fetch. `--name` = filenames only (no blob reads).
- Ranking: exact id/slug > title prefix > title substring > tag > body; ties by path. Substring by default, `--regex` opt-in.

## 7. Tasks

Rules for every task: test first. A format port starts by translating the cases of `<name>.test.ts` into `#[cfg(test)]` in the new file, run red, then implement. A command starts with a `crates/kh/tests/it/<noun>.rs` case on fake GitHub **and** on a temp local dir. Done = `cargo nextest run -p palette-kaihuman -p kh`, `pnpm run ci` green, and the acceptance commands below print the expected JSON.

| id  | task                                                                                                                                                                                                                                                                                                                                                         | files owned                                                                                                                                                                                                                                  | acceptance                                                                                                                                                                                |
| --- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| T0  | Skeleton and seams. `kh` crate (clap root with all nouns as stubs that exit 1 "not implemented"), `out.rs`, exit codes, `error.rs`, `store/*` (Gh incl. `commit_files`, Local, Mem), fake GitHub git-data endpoints, `ops/mod.rs` + `formats/mod.rs` with every module declared (empty files), deps commit, `kh status`, `kh auth`, `kh repo`.               | `crates/kh/**`, `palette-kaihuman/{Cargo.toml,src/lib.rs,src/error.rs,src/store/**,src/ops/mod.rs,src/formats/mod.rs,src/gh/client.rs,tests/it/fake_github.rs}`, `Cargo.lock`                                                                | `kh status --json`; `kh --help` lists all nouns; store tests: single PUT, 2-file commit, conflict retry, conflict twice = exit 4                                                          |
| A1  | Todos formats: `reschedule`, `todo_views`, `task_board`, `todo_board`, `board_overview`, `complete_todo`/update/rm/milestone ops in `todos.rs`                                                                                                                                                                                                               | `formats/{reschedule,todo_views,task_board,todo_board,board_overview,todos}.rs`                                                                                                                                                              | ported TS cases green                                                                                                                                                                     |
| A2  | `ops/todos.rs` + `kh todo …` (all rows of 5.2 except import)                                                                                                                                                                                                                                                                                                 | `ops/todos.rs`, `kh/src/cmd/todo.rs`, `kh/tests/it/todo.rs`                                                                                                                                                                                  | `kh todo add "x" --due 2026-12-24 --json`, `kh todo list --view today`, `kh todo done <id>` (recurring moves due), `kh todo move` = 1 commit                                              |
| B1  | CSV kinds: `csv`, `habits`, `stocks`, `time_tracking`, `consumption`, `events` upcoming; ops + commands `habit event time stocks consumption csv`                                                                                                                                                                                                            | `formats/{csv,habits,stocks,time_tracking,consumption,events}.rs`, `ops/{habits,events,time,stocks,consumption,csv}.rs`, `kh/src/cmd/` same names, tests                                                                                     | byte-exact round trip of each TS fixture; `kh habit check f --json`                                                                                                                       |
| B2  | JSON kinds: `read_later`, `rss`, `travel`, `vacation`, `timezones`, `bookmarks` (format moved out of `modes/bookmarks.rs` is lane F; here a new `formats/bookmarks.rs`), `streams` (parse + list), `dashboard`, settings edits; ops + commands `later rss travel vacation tz bookmark streams dash settings`                                                 | `formats/{read_later,rss,travel,vacation,timezones,bookmarks,streams,dashboard,settings}.rs`, `ops/` + `kh/src/cmd/` same names, tests                                                                                                       | `kh later add <url>` dedupes by url; `kh travel step move`; `kh rss fetch` against a fixture server                                                                                       |
| C1  | Files + search: kind table, templates, `ops/files.rs` (new/put/mv/mvdir/rm, frozen guard, dashboard fix-up), `search.rs`, blob cache; commands `file search note`                                                                                                                                                                                            | `formats/kinds.rs`, `ops/{files,notes}.rs`, `search.rs`, `store/cache.rs`, `kh/src/cmd/{file,search,note}.rs`, tests                                                                                                                         | `kh file mv a b` = 1 commit; `kh search foo --kind todo --json`; 2k-file perf test                                                                                                        |
| C2  | Knowledge: `wiki_links` (port `wiki-links.test.ts`), `kb` (raw note, lists, `setup` from `kb-skills.ts`, search index read), ideas rest (challenge, dump, summary, status, import), prompts/commands rm, dumps, log; commands `kb wiki idea dump prompt command log skills`                                                                                  | `formats/{wiki_links,kb,ideas,prompts,commands}.rs`, `ops/{kb,wiki,ideas,dumps,prompts,commands,log}.rs`, `kh/src/cmd/` same names, `kh/assets/skills/**`, tests                                                                             | `kh kb setup --check` exit 6 when missing; `kh wiki backlinks x`; `kh idea import < blocks.txt`                                                                                           |
| D1  | Business base: `jsonl` append/replace, `edit_yaml`, `next_number`/`find_gaps`, `status`, `reminders`, `jurisdiction`, actions clients/stage/time/payments/offers; commands `client project btime payment offer business(status,attention,reminders,profile,enable)`                                                                                          | `formats/business/{jsonl,yaml,numbering,status,reminders,jurisdiction}.rs`, `formats/business/actions/{clients,stage,time,payments,offers}.rs`, `ops/business_base.rs`, `kh/src/cmd/{client,project,btime,payment,offer,business}.rs`, tests | `edit_yaml` keeps comments (TS cases); `kh btime timer stop` = jsonl append + delete in 1 commit                                                                                          |
| D2  | Business documents: actions drafts/credit/expenses/contracts, `issue` (+ console `issue-flow` checks, frozen clashes), `vat`, `csv`, `year_export` + store zip, `documents`, `check`; commands `draft invoice expense contract vat doc` + `business check\|csv\|export`                                                                                      | `formats/business/{issue,drafts,vat,csv,year_export,documents,check,zip}.rs`, `formats/business/actions/{drafts,credit,expenses,contracts}.rs`, `ops/business_docs.rs`, `kh/src/cmd/{draft,invoice,expense,contract,vat,doc}.rs`, tests      | fixture repo (`fixture-repo.test-helper.ts`): `kh draft issue <id> --dry-run` = same number + totals as TS; `kh business check` exit 0, exit 6 after editing an issued file with `--base` |
| E1  | P3 e-invoice: `en16931`, `xml`, `xrechnung` (UBL + CII) against the TS golden files, `gaps`                                                                                                                                                                                                                                                                  | `formats/business/{en16931,xml,xrechnung}.rs`, `tests/fixtures/einvoice/**`, `kh/src/cmd/invoice.rs` (xml part, after D2)                                                                                                                    | golden XML byte-equal                                                                                                                                                                     |
| E2  | P3 share links: `share_crypto` (AES-256-GCM, iv‖ct, key base64url), worker client, `links.jsonl`, `events` sync                                                                                                                                                                                                                                              | `formats/share_crypto.rs`, `ops/share.rs`, `kh/src/cmd/share.rs`, tests (fake worker)                                                                                                                                                        | TS crypto vectors decrypt; upload then failed commit = revoke                                                                                                                             |
| E3  | P3 sheet eval: `sheet/{parse,eval,functions,graph,shift,values,locale}`; `kh sheet show --eval`; structural `merge` for todos/read-later/actionlog/sheet + `kh file put --base`                                                                                                                                                                              | `formats/sheet/**`, `formats/merge.rs`, `ops/sheet.rs`, `kh/src/cmd/sheet.rs` (P1 part of sheet = csv-io/addr/meta/model also here, done in B1's wave if E3 starts early)                                                                    | ported sheet + merge TS cases                                                                                                                                                             |
| F   | Reuse + docs: palette `modes/{files,ideas,capture,business,prompts,commands,bookmarks,actions}.rs` and `cli.rs` call `ops::*` (delete duplicated write code; plugin tests stay green unchanged), `kh` AGENTS.md, README + site page, `project.md` bullet, `pnpm agents:index`, delete `docs/plans/kh-ref/`, owner TODO (release archive, teach doc for `kh`) | `palette-kaihuman/src/{modes/**,cli.rs}`, `docs/**`, `site/**`, `README.md`                                                                                                                                                                  | `cargo nextest run -p palette-kaihuman -p magic-palette`; `git grep kh-ref` empty                                                                                                         |

## 8. Dropped or deferred (stated)

- **Dropped (UI-only):** due notifications, demo mode, PWA/Android shortcuts, extension onboarding and auth bridge, `/auth/cli` page (kh is the client side), zen mode, CodeMirror, tile drag layout, sheet grid/clipboard/undo, theme, cheatsheet/shortcuts pages, KB commands modal (agent slash commands; `kh kb setup` installs them), wiki graph and image rendering, AI panel, old CLI `server` (chat proxy) and its TUI screens, `command run` (print only).
- **Dropped:** rendering `documents/*.md` to PDF (browser print via narro; no pure-Rust equivalent worth the size). `kh doc check` validates instead. Issued invoice PDFs: kaihuman does not make them either.
- **Deferred P3:** e-invoice XML (E1), share links (E2), sheet formulas and structural merge (E3), `.enc` files, TickTick import, streams write ops, offline spool for capture/ideas, `invoice attach`.
- **Deferred, no task yet:** browser-extension-only data (`browser.pinnedtabs.json`, `browser.status.json`): readable with `kh file cat` only. Console freshness polling and UNSYNCED queue: not needed (each command reads fresh).

## 9. Gaps, resolved in T0 from `kh-ref/packages/{core,ui}`

1. **`.enc` format** (`core/src/utils/crypto.ts`, fixtures `crypto.test.ts`): PBKDF2-HMAC-SHA256, 100 000 iterations, salt 16 bytes, IV 12 bytes, AES-256-GCM, tag 128 bit appended to the ciphertext, no AAD, plaintext UTF-8. File body = base64 of the ASCII text `<saltHex>:<ivHex>:<cipherHex>` (lowercase hex, no header). Decrypt also accepts `kh2:pbkdf2-sha256:<iter>:<saltHex>:<ivHex>:<ctHex>` (iter 100k to 5M, salt ≥ 16 bytes, IV exactly 24 hex) and input with `:` that is not base64-wrapped; nothing writes `kh2`. Passphrase NFC-normalised, retried raw. New File appends `.enc` to the name. Owner: E2 (`formats/enc.rs`, port the fixtures). The "remember password" store (`password.store.ts`) is browser-only: dropped.
2. **`commitFiles`** (`core/src/services/github.service.ts:395-479`, `commit-files.test.ts`): get ref (moved from `expectedHeadSha` = conflict before any write), get commit, one blob per file (base64), tree with `base_tree` = head tree (mode `100644`; delete = `sha: null`), commit with parent = head, ref PATCH without force; 409/422 on the PATCH = conflict; no retry inside (callers retry: `upsertRepoFile` 3 times on 409/422). "Skipped" = only `.github/workflows/*` paths, dropped and retried once when tree/ref answers 403/404. **T0:** `Client::commit_files` does the same calls; `kh` refuses workflow paths up front (`store::check_path`) instead of skipping; the retry (once) lives in `Store::edit`/`edit_many`.
3. **Navbar**: in the repo, key `navbar` (array of ids) of `<app>/.dashboard.config.json` (`.kh`, legacy `.lifeos`; `dashboard-config.ts:59-67`). Ids: `dashboard files board tasks shortcuts wiki knowledge actionLog ideas business graph commits` (`models/types.ts:74-86`). Default when absent: `dashboard files board ideas shortcuts`, plus `business` when business is enabled (`navbar-items.ts:40-44`; SettingsView omits `business`: follow `defaultNavbar`). Owner: B2 with `dashboard` (`ops/dashboard.rs`, `cmd/navbar.rs`).
4. **New File templates** (`ui/.../NewFileWizard.tsx:55-217`; C1 puts them in `formats/kinds.rs`): `.md` empty; `.actionlog.md` `---\n---\n\n# Action Log\n\n`; `.prompts.md` `# Prompts\n`; `.commands.md` `# Commands\n`; `.todos.md` `- [ ] New Task`; `.data-collection.csv` `name::created,type::auto:date;name::Value,type::number,unit::#\n`; `.habit.csv` `id,title,frequency,target,history\n`; `.rss.json` `{"feeds":[],"readItems":[]}` pretty; `.events.csv` `id,title,date,type,description\n`; `.consumption.csv` `created\n`; `.stocks.csv` empty; `.sheet.csv` empty; `.timezones.json` `[]`; `.readitlater.json` `{"items":[]}` pretty; `.bookmarks.json` `{"bookmarks":[],"updatedAt":""}` pretty; `.travel.json` = serialize(parse("")) (name = current year); `.vacation.json` = serialize(emptyVacation("Vacation")); `.settings.json` = serialized default palette settings (folder `.kh`, name `command-palette`); `.board-overview.json` `{}`. "Pretty" = `JSON.stringify(v, null, 2)`: check the wizard for a trailing newline when porting.
5. **SearchModal**: one list capped at 50, order commands, filename matches (default 10, prefix before substring), content matches (code search `per_page=10`); deduped by path; no group headings. `kh search` keeps its own ranking (section 6) and `--limit` default 50.
6. Habit suffix: `*.habit.csv` (confirmed by the wizard).
7. Still unverifiable here: real GitHub (rate limits, git data API on a large tree; a `truncated` tree is an error in `Client::tree_at`), real keyring, share worker, KoSIT validation (golden compare only). `budget` and `data-collection` widget logic beyond the template: not ported (generic `kh csv`).

## T0 seams (frozen)

- `palette_kaihuman::error::KhError` (codes, exits, `from_status`).
- `store`: `Store` (`kind name tree read commit`, provided `edit`/`edit_many` = re-read + re-apply once, then `Conflict`), `Entry File Base Change Commit Edits EditFn EditManyFn`, `check_path`, `content_sha` (local/mem version id: SHA-256 of the git blob framing, 40 hex; not a git sha), `DryRun`, `Store for Arc<S>`; backends `gh::GhStore`, `local::LocalStore` (`discover`, `--commit` = `git add -A` + `git commit` with hooks off), `mem::MemStore` (`interfere` = foreign write before the next commit). `store/cache.rs` and `search.rs` are empty, owned by C1.
- `gh/client.rs` adds `default_branch head tree_at blob read_bytes put_bytes delete_file commit_files` (typed `KhError`); fake GitHub serves the git data API (`tests/it/fake_github.rs`, header comment).
- `ops::{Ctx, Outcome}` and every ops/formats module (business ones too) declared, empty, owner in the first doc line.
- `crates/kh`: `cli.rs` (all nouns, global flags, dispatch), `ctx.rs` (`backend store op now confirm token secrets`; `KH_NOW`, `KH_TEST_SECRETS` for tests), `out.rs` (`object outcome list note error`), `cmd/<noun>.rs` stubs (exit 1), `tests/it/main.rs` with every noun's test module declared (lanes fill `<noun>.rs`, never edit `main.rs`). Lanes replace only their `cmd/<noun>.rs` (`Args` + `run`). `kh status|auth|repo|help --agent` work.

## 10. Session split

Order: T0 alone, then waves. Lanes in one wave own disjoint files (table in 7); nobody but T0 edits `Cargo.lock`, `lib.rs`, the two `mod.rs`, `kh/src/cli.rs`, `gh/client.rs`. A lane that needs a new dep or module stops and reports. Each session: branch work lands on `claude/vibrant-archimedes-759v36` by fetch + merge (no rebase, no force), commits `feat(kh): …`.

| wave | session | model  | tasks  | why this model                                              |
| ---- | ------- | ------ | ------ | ----------------------------------------------------------- |
| 0    | S0      | opus   | T0     | seams, store conflict logic, frozen module lists            |
| 1    | S1      | sonnet | A1, A2 | mechanical ports with TS tests                              |
| 1    | S2      | sonnet | B1, B2 | mechanical ports, many small formats                        |
| 1    | S3      | sonnet | C1, C2 | files/search/knowledge; search perf test                    |
| 2    | S4      | opus   | D1, D2 | money, numbering, frozen files, issue invariants            |
| 2    | S5      | sonnet | E3     | sheet engine + merge (large, well tested in TS)             |
| 3    | S6      | opus   | E1, E2 | golden XML, crypto wire format                              |
| 3    | S7      | sonnet | F      | plugin reuse, docs, delete `kh-ref` (last, after all lanes) |

Wave 2 may start with wave 1 (files are disjoint); it is listed later only to keep at most 3 sessions at once (AGENTS.md rule). v1 = waves 0 to 2 without E3's eval (P1 + P2). F runs once after the last code lane, so `kh-ref` stays until then.
