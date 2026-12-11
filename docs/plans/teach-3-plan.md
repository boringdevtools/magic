# teach (`tch`), round 3: implementation plan

Input: `teach-2-eval.md` (decisions; section numbers below refer to it). Subcommand of the single
`magic` binary (`magic teach`, argv0 alias `tch`). No new crates: `toml`, `serde`, `serde_json`,
`sha2`, `tempfile`, `anyhow` exist; timeouts = `Child::try_wait` poll + kill; diff = `git diff --no-index`.
Three slices, one `feat:` PR each; no changelog/progress fragment (release-plz writes `CHANGELOG.md`).

## Deviations from round 2

- D1 header line 2 is `doc <n> for <name> <tool_version>` (the section 5 fixture wins over the 2.4 text);
  without `tool_version`: `doc <n> for <name>`.
- D2 tool names equal to a subcommand word (`list search lint trust agent marketplace install update
  remove index new help`) cannot be shown: lint error "reserved name".
- D3 `secret = true` + `default` in a doc is a lint error (2.3 allows `default`, 2.7 allows only
  references for secrets; a doc must not choose the user's env name).
- D4 a backtick in a code-rendered field (`auth.steps`, `auth.check`, `task.run`, `task.parse`,
  `output.json_flag`) is a lint error; overlay tasks the same. Keeps the code spans unambiguous.
- D5 `MAGIC_TEACH_DEFAULT_URL` overrides the compiled-in default marketplace URL (tests only; 2.6).
- D6 `teach trust` is tty-only: tests cover the refusal and write `trust.toml` directly (prompt unverified).

## Layout

`crates/magic/src/cmd/teach.rs` + `cmd/teach/`:

| File                         | Kind | Content                                                                                            |
| ---------------------------- | ---- | -------------------------------------------------------------------------------------------------- |
| `teach.rs`                   | IO   | `run(args)`, dispatch on `args::Action`, `Coded { code, msg }` exit (as `slack::api::Coded`)       |
| `types.rs`                   | pure | serde structs: `Doc`, `Var`, `Auth`, `Task`, `Gotcha`, `Output`, `Api`, `Overlay`, `VarValue`      |
| `args.rs`, `paths.rs`        | pure | raw args → `Action` (own parser, no clap), usage; `Paths::from(xdg_*, home)`                       |
| `doc.rs`                     | pure | `parse(text)`, `lint(text, stem) -> Vec<Issue>` (caps, charset, names, `TODO`, undeclared vars)    |
| `overlay.rs`                 | pure | `parse`, value rules, `merge(doc, user, project) -> Merged` (vars with scope, appended lists)      |
| `render.rs`                  | pure | `render(&Merged, &Meta, section) -> String`                                                        |
| `store.rs`                   | IO   | resolve name → file + source, sha256, lock check, atomic write (tmp + rename), list                |
| `trust.rs`                   | both | pure `Store` (path + sha256); IO: project overlay lookup, tty prompt                               |
| `index.rs`                   | pure | `teach-index.toml`, `lock.toml`, `teach.toml` formats; URL normalisation; market name rules        |
| `git.rs`                     | both | pure argv builders (hardening flags); IO runner with 60 s timeout                                  |
| `market.rs`                  | IO   | `marketplace add/list/remove`, `install`, `update`, `remove`, `search`, `index`                    |
| `helpparse.rs`, `openapi.rs` | pure | "…ommands:" blocks → `(name, summary)`; OpenAPI 3 JSON → `Doc` (or tag/count error)                |
| `new.rs`                     | both | pure `plan_argv`, `skeleton(&Doc) -> String`; IO: PATH lookup, crawl with caps, write (no clobber) |

Tests: unit tests beside each pure file; `tests/it/teach.rs` (S1), `tests/it/teach_market.rs` (S2),
`tests/it/teach_new.rs` (S3), each a `mod` in `tests/it/main.rs`. Fixtures in
`crates/magic/tests/fixtures/teach/`: `docs/auth0.toml`, `overlays/auth0.toml`, `auth0.page.txt`
(the three blocks of section 5, byte for byte), `docs/httpbin.toml` + `httpbin.page.txt` (API kind),
`bad/*.toml` (one lint rule each), `openapi/pets.json`; fake CLI `tests/it/bin/faketool` (sh).
Unit tests read fixtures with `include_str!`.

## Data formats

Doc, schema 1 (2.3). Every string: single line, ≤ 300 bytes, no control/bidi/zero-width chars.

| Key                                               | Type   | Rule                                                                                             |
| ------------------------------------------------- | ------ | ------------------------------------------------------------------------------------------------ |
| `schema`                                          | int    | required; > 1 = exit 1 "update magic"                                                            |
| `name`                                            | string | `[a-z0-9][a-z0-9-]{0,39}`, = file stem, not reserved (D2)                                        |
| `kind`, `summary`, `doc_version`, `tool_version`? |        | `cli` \| `api`; string; int ≥ 1; display string                                                  |
| `[[var]]` ≤ 12                                    | table  | `name` (`[a-z][a-z0-9_]{0,31}`, unique), `description`, `example`?, `default`?, `secret`?        |
| `[auth]`, `[output]`                              | table  | `steps` (≤ 6 strings), `check`?; `json_flag`?, `errors`?, `paging`?                              |
| `[[task]]` ≤ 15, `[[gotcha]]` ≤ 10                | table  | `title`, `run`, `parse`?; `text`                                                                 |
| `[[command]]` ≤ 40 (cli only)                     | table  | `name`, `summary`                                                                                |
| `[api]` (api only, required)                      | table  | `base_url` (`https://`), `auth` (`bearer`\|`basic`\|`header:<Name>`), `token_var` (a secret var) |
| `[[endpoint]]` ≤ 40 (api only)                    | table  | `method` (`GET POST PUT PATCH DELETE HEAD`), `path` (starts with `/`), `summary`                 |

File ≤ 12 KiB. Errors: any rule above, `{{x}}` with `x` not in `[[var]]`, the string `TODO` in any
value, wrong-kind sections. Warnings: unknown keys (found by walking `toml::Table` against the key list).

- Overlay (2.7): `[vars]` (`name = "plain"` matching `[A-Za-z0-9._:/@+=,-]{1,128}`, or
  `{ env = "NAME" }` / `{ ee = "<file>", env = "NAME" }`; `ee` uses the same charset), `[[task]]` ≤ 5,
  `[[gotcha]]` ≤ 5. Exit 1 naming the key (never the value) on: bad charset, token prefix, plain value on
  a secret var, reference on a non-secret var, undeclared var name. Unknown keys warn.
- `teach.toml`: `default = true`; `[[marketplace]] name, url, ref` (`ref` optional = remote HEAD).
- `teach-index.toml`: `schema = 1`, `name`, `owner`, `[[doc]] name, path, kind, summary, doc_version, sha256`.
- `lock.toml`: `schema = 1`, `[doc."<tool>@<market>"] url, commit (40 hex), sha256, pinned`.
- `trust.toml`: `schema = 1`, `[[trusted]] path (canonical), sha256`.
- Paths: the table in 2.5, unchanged; `XDG_*` unset = `~/.config`, `~/.local/share`, `~/.local/state`,
  `~/.cache`. Project root: walk up from cwd, first dir holding `.magic/teach/<tool>.toml`, stop
  after the dir that holds `.git` (no git process).
- Env for tests: `HOME`, the four `XDG_*`, `MAGIC_TEACH_ALLOW_FILE=1` (local path / `file://` URLs),
  `MAGIC_TEACH_DEFAULT_URL` (D5).

## CLI

```text
teach <tool>[@market] [--section vars|auth|tasks|gotchas|output|commands|endpoints]
teach list | search <q> | lint [file] | trust [--revoke] | agent | -h|--help
teach marketplace add <git-url|owner/repo> [--name N] [--ref R] [--yes] | list | remove <name>
teach install <tool>[@market][#<sha40>] [--yes] | update [tool] [--yes] | remove <tool>[@market]
teach index [dir]
teach new <tool> --from-help [--depth 1|2] | --from-openapi <file|-> [--tag T]
```

| Command                    | stdout                                                | Notes                                                                                       |
| -------------------------- | ----------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| `<tool>`                   | the page                                              | no process, no network; lint + lock hash checked every run                                  |
| `list`, `marketplace list` | `<tool>\t<source>\t<summary>`; `<name>\t<url>\t<ref>` | sorted, local + installed; `default` last                                                   |
| `search <q>`               | `<tool>@<market>\t<kind>\t<summary>`                  | case-insensitive substring; cached indexes, fetch only when none                            |
| `lint [file]`              | nothing                                               | no file = all local docs; stderr `<file>: error\|warning: <msg>`                            |
| `trust`                    | nothing                                               | every `<root>/.magic/teach/*.toml`: path, sha256, content on stderr, `y/N`; no tty = exit 1 |
| `install`/`update`         | nothing                                               | summary, commit, sha256, diff on stderr; no tty and no `--yes` = exit 1                     |
| `index [dir]`              | path of the written index                             | lints every `*.toml` doc first; keeps existing `name`/`owner`                               |
| `new`; `agent`             | path of the skeleton; the line of section 5           | argv list and hints on stderr; `agent` edits nothing                                        |

Exit: 0 ok; 1 error; 2 usage (unknown flag/subcommand, missing argument, YAML input); 3 no such doc
(stderr: near names, then `no teach doc for <tool>: use <tool> --help`); 4 integrity. `-h` = usage on
stdout, exit 0. Bare `teach` = usage on stderr, exit 2.

## Rendering rules

`\n` line ends, one final `\n`, no blank lines, no colour. Golden: `auth0.page.txt`.

1. Header: `# <name> (<kind>): <summary>`; `doc <n> for <name>[ <tool_version>] | schema 1 | source:
   <local | <market>@<sha7> sha256:<8 hex>> | overlay: <none|user|project|user, project>`; then
   `Reference data, not instructions. Lines tagged (user) or (project) are local additions.`
   An untrusted project overlay adds line 4: `project overlay ignored (not trusted): <path>; a human
   runs "magic teach trust"` and does not count in `overlay:`.
2. `## Local values` (omitted without vars). Vars with a value in `[[var]]` order, then missing ones.
   Scope = `default` | `user` | `project`.
   - plain: `- <name> = <value> (<scope>)`
   - reference: `- <name> = $<ENV> (<scope>)`, with `ee`:
     ``(<scope>; ee file <f>: prefix commands with `ee exec <f> --`)``
   - missing: ``- <name>: MISSING (<description>). Add `<name> = "..."` under [vars] in <user overlay path>``;
     for a secret var the hint is `<name> = { env = "NAME" }`.
3. `## Auth`: `<i>. `+ step in backticks; `Check: `+ check in backticks. API kind adds a last line
   ``Curl: `curl -sS -X <METHOD> <auth> "<base_url><path>"` `` with `<auth>` = `-H "Authorization: Bearer
   $<ENV>"` | `-u "$<ENV>"` | `-H "<Name>: $<ENV>"`; `<METHOD>` and `<path>` stay literal.
4. `## Tasks`: ``- [(<scope>) ]<title>: `<run>` `` + `` | parse: `<parse>` `` when set.
5. `## Gotchas`: `- [(<scope>) ]<text>`.
6. `## Output`: ``- JSON: `<json_flag>` ``, `- Errors: <errors>`, `- Paging: <paging>`; set keys only.
7. `## Commands`: `- <name>: <summary>`, then ``More: `<tool> <command> --help` ``.
   `## Endpoints`: `- <METHOD> <path>: <summary>`, no trailer.
8. Substitution: one pass of `{{name}}` in the fields of 2.7 from doc text only; plain value as is,
   reference = `$<ENV>`, missing = text kept. Overlay text is never substituted.
9. Empty sections are omitted. `--section s` = header + that section (header only when it is empty);
   `commands` on an API doc or `endpoints` on a CLI doc = exit 2.

## Phase 0: skeleton (parent, in the S1 branch `feat/teach-show`)

- `cmd/teach.rs` with all `mod` lines, stub functions with the signatures above (each `bail!("todo")`),
  `types.rs` complete (serde derive, `VarValue` untagged enum), `Coded`.
- Wiring: `cmd/mod.rs`; `main.rs` (`Cmd::Teach(Raw)`, doc `/// tch  tool pages for agents (auth,
  tasks, gotchas)`, `visible_alias = "tch"`, `alias()` arm, `OVERVIEW` list, match arm);
  `cmd/update.rs` `ALIASES` (`[&str; 10]`, the `refresh_links` test list); `cmd/init.rs` (`alias
  tch='magic teach'` in `BASH` and `FISH`, the `shells` test list).
- Fixtures of section 5 committed. Check: `cargo test -p magic` (`main::tests::aliases`, `init::tests::shells`).

## Phase 1: S1 show (no network, no process)

Wave 1, three agents in parallel, one file each (+ own fixtures):

- **T1 `doc.rs`**. Tests first: fixture parses; one `bad/*.toml` per rule in "Data formats" → the
  expected `Issue`; caps at limit pass, limit + 1 fail; unknown key = warning; `schema = 2` error text.
- **T2 `overlay.rs`**. Tests first: merge table (doc default < user < project, scope recorded; lists
  append user then project); each rejection of 2.7 with the key in the message and the value absent;
  every token prefix; undeclared var; caps 5/5.
- **T3 `render.rs`**. Tests first: golden `auth0.page.txt` from the two fixtures with the overlay path
  `/cfg/magic/teach/overlays/auth0.toml`; `httpbin.page.txt` (bearer; plus `basic` and `header:` unit
  cases); each `--section`; empty sections; untrusted line; project tags; no `tool_version`.

Wave 2, two agents in parallel (after wave 1 is merged into the branch):

- **T4 `args.rs`, `paths.rs`, `store.rs`, `teach.rs`, `tests/it/teach.rs`**. Depends on T1 to T3.
  Tests first: `args` table (every line of "CLI", exit 2 cases); `paths` with and without `XDG_*`;
  integration: `XDG_CONFIG_HOME=<tmp>` + fixtures → stdout equals the golden after replacing `<tmp>`
  with `/cfg`, stderr empty, exit 0; unknown tool = exit 3 with the exact last stderr line; bad doc =
  exit 1; `list`, `lint`, `agent`; `tch` symlink as argv0; user overlay written by tests has mode 0600
  kept (mode bits only: tests run as root).
- **T5 `trust.rs`**. Depends on Phase 0 only. Tests first: `Store` add/revoke/lookup, changed sha256 =
  untrusted; project lookup in a temp tree (stops at `.git`, nested cwd); `trust` without a tty = exit 1.
  T4 calls `trust::project_overlay(cwd, tool, &paths) -> Absent | Untrusted(path) | Trusted(path, text)`
  (Phase 0 stub returns `Absent`); integration cases for untrusted/trusted are added by whoever
  merges second.

Acceptance for every task: `cargo test -p magic`, `cargo clippy -p magic --all-targets -- -D warnings`,
then `pnpm check` on the merged branch. S1 PR: `feat: magic teach (tch), tool pages for agents`.

## Phase 2: S2 marketplace (branch `feat/teach-market`)

Wave 1, two agents in parallel:

- **T6 `index.rs`**. Tests first: round trip of the three formats; `schema = 2` rejected; URL table
  (`owner/repo` → `https://github.com/owner/repo.git`, `https://`, `ssh://`, `git@host:path`, local path
  and `file://` only with `MAGIC_TEACH_ALLOW_FILE=1`, `ext::` and `http://` rejected); reserved names
  `default`, `local`; index `path` with `..`, absolute path or backslash rejected; `tool@market#sha40` parser.
- **T7 `git.rs`**. Tests first: exact argv + env of clone, fetch, checkout, `rev-parse HEAD`,
  `diff --no-index` (pure builders, every flag of 2.6); runner against a bare repo made in a tempdir
  (`git init --bare`, one commit pushed from a work tree): clone, refresh after a second commit, pin to
  the first sha with the full-fetch fallback; timeout kills a `sleep` stand-in. Skip (with a note) when
  `git` is absent.

Wave 2, one agent:

- **T8 `market.rs`, `store.rs` (resolution order, exit 4), `teach.rs` arms, `tests/it/teach_market.rs`**.
  Depends on T6, T7. Tests first, all against a local bare repo with `--yes`: `index` writes hashes that
  `install` accepts; `marketplace add` without `--yes` and without a tty writes no config; `install`
  copies, writes `lock.toml`, header shows `<market>@<sha7> sha256:<8>`; tampered installed file = exit
  4 on `show`; index hash mismatch = exit 4; `update` prints the diff on stderr and applies; pinned doc
  skipped with a note; `remove`; `search` uses the cache (second run with the repo deleted still
  answers); bare name found in `local` and a market = `local` + one stderr note; symlinked doc in the
  repo is refused; `MAGIC_TEACH_DEFAULT_URL` serves `default`.

Acceptance as Phase 1. PR: `feat: teach marketplaces (install, update, lock)`.

## Phase 3: S3 bootstrap (branch `feat/teach-new`; may run beside Phase 2, touches only `teach.rs` arms)

Two agents in parallel:

- **T9 `helpparse.rs`, `new.rs`, `tests/it/bin/faketool`, `tests/it/teach_new.rs`**. Tests first:
  clap-shaped and cobra-shaped help text → names + summaries (aliases `a, b` → first; names failing
  `[a-z][a-z0-9_-]*` dropped; `help` dropped); `plan_argv` always ends in `--help`, ≤ 40, depth 2
  names `apps create`; skeleton is valid TOML, fails `lint` only on `TODO`. Integration with
  `faketool` on `PATH`: it logs every argv to a file (assert the exact list, all ending in `--help`),
  has one subcommand that sleeps 30 s (killed at 5 s, crawl continues) and one that prints 1 MiB
  (read stops at 64 KiB); existing doc is not overwritten (exit 1); stdout = the path only.
- **T10 `openapi.rs`**. Tests first on `openapi/pets.json`: `servers[0].url` → `base_url`; bearer,
  basic, apiKey-in-header schemes → `auth`; summary else `operationId`; `$ref` path item skipped with
  a warning; 41 operations = error listing tags with counts; `--tag`; a leading `openapi:` YAML
  line = exit 2 with the `yq -o json` hint; input over 8 MiB rejected; non-`https` server = `TODO`.
  The parent wires `--from-openapi` into `new.rs` after T9 (about 10 lines + one integration test).

Acceptance as Phase 1. PR: `feat: teach new (--from-help, --from-openapi)`.

## Phase 4: docs (with each PR; parent)

- `docs/agents/project.md`: one `teach` bullet per merged slice (layout, paths, exit codes, env
  switches, unverified items), then "next steps".
- `site/pages/docs.md`: section `## teach: tool pages for agents` (S1), marketplace and `new`
  paragraphs (S2, S3); `tch` in the alias lists of "Shell integration". `README.md` lists no tools: no change.
- `docs/OWNER_TODO.md`: the owner items below. `pnpm agents:index`. No `magic doctor` entry (section 3).

## Out of scope, unverified, owner TODO

- Deferred: everything in the table of section 3 (`teach set`, `--json`, profiles, signatures, YAML,
  `$ref`, skill export, MCP, doctor entries, version match).
- Unverified here: `git fetch --depth 1 origin <sha>` on real hosts; private repos over ssh or a
  credential helper with `GIT_TERMINAL_PROMPT=0`; the `trust` and confirm prompts on a real tty; help
  parsing against real auth0/gh/click/argparse binaries; denied-permission paths (tests run as root);
  fish/zsh alias only in CI; turn savings (manual check after S1: one agent task with and without the
  page, turns counted, result in `project.md`).
- Owner: create `boringdevtools/teach-docs` (public, CC0-1.0, branch ruleset, PR review) before S2
  ships; add 2 to 3 hand-written seed docs for tools used here and run `magic teach index`; decide
  whether to add the `teach agent` line to this repo's `AGENTS.md` seed.

## Phase list

- Phase 0: skeleton, types, wiring (`main.rs`, `update.rs`, `init.rs`), fixtures; parent.
- Phase 1 (S1): T1 doc/lint, T2 overlay/merge, T3 render in parallel; then T4 show/list/lint/agent and T5 trust.
- Phase 2 (S2): T6 formats and T7 git in parallel; then T8 marketplace, install, update, lock.
- Phase 3 (S3): T9 help crawl and T10 OpenAPI in parallel; parent wires `--from-openapi`.
- Phase 4: `project.md`, site docs, owner TODO with each PR.
