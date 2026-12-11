# teach, round 1: study

Scope: prior art, problem, options. Each option has a recommendation; round 2 decides, round 3 plans.
Marks: **[V]** verified here on 2026-12-11 (web fetch, npm registry, code); **[U]** from memory, not verified.
Web access worked in part: docspack.dev, the npm registry, code.claude.com, agentskills.io and raw tldr pages
were read. `github.com/docspack/docspack` itself was not readable (404 unauthenticated, GitHub API closed for
this session), so docspack facts come from its npm README (1.5.0) and `docspack.dev/llms.txt`, not the repo.

## 1. Problem

An agent that meets an unknown CLI (auth0, tsuga) or an API without a CLI spends turns on `--help` crawling,
wrong flags, auth errors and questions such as "which tenant?". The facts it needs are small and stable:
how to authenticate, 5 to 15 common tasks, output parsing, traps, and the local constants of this
user/project. `magic teach <tool>` prints exactly that, once, in a bounded and reproducible form.

Requirements: (R1) one command, compact, deterministic output; (R2) versioned structured "teach doc", CLI and
API variants; (R3) marketplace = git repo with an index, default + custom/private, pinning + verification;
(R4) local overlay (tenant ids, regions, profiles) merged into the output, project and user scope, no
secrets; (R5) bootstrap from `--help` or OpenAPI.

Constraints from this repo **[V]**:

- Single binary; new tool = `Cmd::Teach(Raw)` + `alias()` entry in `main.rs` + `cmd/teach.rs` + `cmd/teach/*.rs`,
  own arg parsing on raw args (as `cmd/slack.rs`). Free alias names: `tch` (proposed), `th`.
- Present crates: `toml 1.2`, `serde`, `serde_json`, `ureq 3`, `sha2 0.10`, `flate2`, `tar`, `tempfile`, `clap`,
  `anyhow`. Absent: any YAML parser, any git library, a Markdown parser, a tokenizer, a template engine.
- House rule (slack plan): no new crates unless unavoidable; external tools are run as processes
  (`op`, `rclone`, `7za`, `hyprctl`). `cmd/update.rs` already downloads GitHub archives with `ureq` + `tar` + `sha2`.
- Conventions: config `$XDG_CONFIG_HOME/magic/<tool>.toml`, state `$XDG_STATE_HOME/magic/<tool>/`, data
  `$XDG_DATA_HOME/magic/<tool>/`, cache `$XDG_CACHE_HOME`; atomic tmp+rename writes; exit 0/1/2 (usage)/3/4
  (ee: 4 = integrity); pure logic in small modules with unit tests; fake servers in `tests/it`.
- Release targets are musl Linux + macOS: no C libraries (rules out libgit2).

## 2. Prior art

| Name                                        | What it is                                                                                                                                                                                                                                                                                                                                                          | Borrow                                                                                                                                                                                                                                   | Falls short for teach                                                                                                                                                                                                                                           |
| ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| docspack 1.5.0 **[V]**                      | Node (>= 22.5) CLI, MIT, "experimental", last release 2026-10-11. Docs packages are npm packages (`.llms/manifest.json`, `.llms/chunks/*.md`, `llms.txt`); `sync` indexes them into one SQLite FTS5 db; `ask <question>` returns 3 chunks / 3000 tokens max, offline; `mcp` serves the same; `agent install` edits `AGENTS.md`                                      | Budget counted before output; "one line in AGENTS.md" as the whole integration; `agent install/check`; exit 3/4 = nothing matched; `doctor`/`eval` for authors; per-command digest; version shown in the answer header                   | Needs Node + npm; registry = npm (private = npm registry, not a git URL); retrieval by question, so the output depends on ranking; no account/tenant overlay; no tasks/gotchas/auth schema; docs follow library versions, not "how do I operate this tool here" |
| cmdspec 0.2.0 (docspack) **[V]**            | YAML/JSON description of a CLI: arguments, options with types and defaults, `effects` (read/destructive/idempotent), stdout types, exit statuses, examples; converts Usage (KDL) and OpenCLI without loss; `digest` prints one command as a help-page-shaped block (largest example 544 tokens)                                                                     | The digest shape and its fields (`effects`, `exit`, `stdout`); "words, not notation" (measured: 3.2 % cost); import path for vendors that publish cmdspec/Usage/OpenCLI                                                                  | Reference only: no auth, tasks, gotchas, local values. YAML-first. Spec text is in the unreadable repo                                                                                                                                                          |
| LAPIS (via `@docspack/lapis`) **[V] claim** | Compact notation for one OpenAPI operation (`name METHOD /path`, `> body`, `< response`, `@auth`); README claims 72 to 84 % smaller than OpenAPI JSON                                                                                                                                                                                                               | One block per operation with a runnable `curl`; lookup by `METHOD /path` and by `operationId`; refuse external `$ref` instead of dropping it                                                                                             | A notation the model must be taught; no overlay; third-party format, stability unknown                                                                                                                                                                          |
| tldr-pages **[V]**                          | One Markdown file per command: `# name`, `> summary`, `- task:` + `` `cmd {{placeholder}}` ``; strict lint; many clients                                                                                                                                                                                                                                            | Task-first examples; `{{placeholder}}` syntax that models already know; max about 8 examples; client spec with cache + index                                                                                                             | No auth, output parsing, gotchas, API variant, versioning per tool version, private repos, local values                                                                                                                                                         |
| llms.txt **[U]**                            | `/llms.txt` on a site: H1, blockquote summary, H2 lists of links to Markdown pages                                                                                                                                                                                                                                                                                  | Discovery input for bootstrap (`teach new --from-llms <url>` later)                                                                                                                                                                      | A link list, not usage; unbounded; needs network and crawling; content is vendor prose                                                                                                                                                                          |
| MCP **[U]**                                 | Protocol: a server exposes typed tools/resources to a client                                                                                                                                                                                                                                                                                                        | Nothing for v1; a `teach mcp` resource server is possible later                                                                                                                                                                          | Replaces the CLI instead of teaching it; per-client setup; tool schemas cost context every turn; no server exists for most tools                                                                                                                                |
| Agent Skills `SKILL.md` **[V]**             | Directory + `SKILL.md`: YAML frontmatter (`name` <= 64 chars, `description` <= 1024, optional `license`, `compatibility`, `metadata`, `allowed-tools`), free Markdown body (< 5000 tokens, < 500 lines advised), `references/` loaded on demand                                                                                                                     | Progressive disclosure (about 100 tokens always, body on activation, references on demand); name rules; `teach export --skill` as an output target                                                                                       | Body is free prose (no deterministic merge, no section selection); no overlay; distribution is tied to the agent product                                                                                                                                        |
| Claude Code plugin marketplaces **[V]**     | Git repo with `.claude-plugin/marketplace.json` (`name`, `owner`, `plugins[]`: `name`, `source`, `description`, `version`); sources: relative path, `github`/`url`/`git-subdir` with `ref` + `sha` (40 hex), `archive` with `sha256`; add by `owner/repo` or git URL; private repos use the user's git credentials **[U]**; reserved names; admin allow/block lists | The whole pattern: index file at a fixed path, `name@marketplace` ids, relative sources inside the repo, `ref` + full `sha` pin, `sha256` for archives, reserved names against impersonation, `validate` command, unknown keys = warning | JSON; plugins carry code (hooks, MCP), a much larger trust surface than text docs; heavy schema                                                                                                                                                                 |
| `--help` scraping                           | What agents do today                                                                                                                                                                                                                                                                                                                                                | Bootstrap input; always matches the installed version                                                                                                                                                                                    | Many turns; no tasks, auth flow, gotchas; formats differ per framework; some tools page or prompt                                                                                                                                                               |
| OpenAPI **[U]**                             | JSON/YAML description of an HTTP API                                                                                                                                                                                                                                                                                                                                | Bootstrap input for the API variant; `servers`, `securitySchemes`, `operationId`                                                                                                                                                         | 10k to 1M tokens; no "common tasks"; YAML and `$ref` handling needed                                                                                                                                                                                            |
| cheat.sh / navi / cheat **[U]**             | cheat.sh: `curl cht.sh/<tool>` aggregator. navi: `.cheat` files with `<var>` placeholders filled from shell commands, repos added by git URL. cheat: local cheatsheets with YAML frontmatter and community/personal paths                                                                                                                                           | navi: git-URL repos of sheets, variables with a suggestion source; cheat: personal path shadows community path                                                                                                                           | Human-interactive (fzf); navi runs shell to fill variables (not acceptable for untrusted docs); cheat.sh needs network per call                                                                                                                                 |
| context7 **[U]**                            | Hosted index of library docs served over MCP/HTTP (`resolve-library-id`, then docs by topic)                                                                                                                                                                                                                                                                        | Two-step "resolve name, then fetch bounded docs"                                                                                                                                                                                         | Remote service, non-deterministic ranking, no private docs without the vendor, library docs rather than CLI operation, no overlay                                                                                                                               |

Reading of the table: docspack solves "which docs version" by retrieval; teach solves "what do I type, as
this user, here" by one curated, merged page. Nobody combines a curated per-tool page, a git marketplace and a
local-values overlay. Closest pieces to reuse: tldr placeholders, cmdspec digest fields, marketplace.json pins.

## 3. Options

### 3.1 Doc format

| Option                                    | Pros                                                                                                                                                                                                                    | Cons                                                                                                                                                                           |
| ----------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| A. One TOML file `<tool>.toml`            | Parser + serde present; typed (`[[command]]`, `[[task]]`, `[[gotcha]]`, `[auth]`, `[[var]]`); overlay merge and `--section` are exact; lint is schema validation; renderer owns the output text, so it is deterministic | Prose in multi-line strings is less pleasant to write and review; authors cannot paste existing Markdown as is                                                                 |
| B. Markdown + frontmatter, fixed H2 names | Familiar (SKILL.md, tldr); nice diffs; body can be printed nearly as is                                                                                                                                                 | Needs frontmatter + heading parsing by hand (no Markdown crate); free text weakens determinism, budgets and lint; YAML frontmatter needs a YAML crate (TOML `+++` avoids that) |
| C. YAML (or cmdspec as is)                | Direct reuse of cmdspec documents                                                                                                                                                                                       | New crate (`serde_yaml` is archived **[U]**); YAML typing traps; cmdspec covers only the commands section                                                                      |

Recommendation: **A**. Sketch (fields, not final):

```toml
schema = 1
name = "auth0"            # [a-z0-9-], = file stem
kind = "cli"              # "cli" | "api"
summary = "Auth0 tenant management CLI"
tool_version = ">=1.4"    # doc was written against; warning if `version_cmd` output is outside
version_cmd = ["auth0", "--version"]
doc_version = "3"         # bumped by the author
[[var]]                   # values the overlay must or may supply
name = "tenant"; description = "tenant domain"; example = "acme.eu.auth0.com"; required = true
[auth]
steps = ["auth0 login --domain {{tenant}} --client-id {{client_id}} --client-secret \"$AUTH0_CLIENT_SECRET\""]
check = "auth0 tenants list --json"
env = ["AUTH0_CLIENT_SECRET"]          # names only
[[task]]
title = "List applications"; run = "auth0 apps list --json"; parse = "jq -r '.[].client_id'"
[[command]]               # reference, cmdspec-like
path = "apps create"; summary = "…"; effects = ["write"]; options = [{ name = "--type", values = ["native", "spa"] }]
[[gotcha]]
text = "Without --json the CLI prints a table and prompts on a tty; always pass --json and --no-input."
[output]
json_flag = "--json"; errors = "stderr, exit 1"
[api]                     # kind = "api" only
base_url = "https://{{tenant}}/api/v2"
[[endpoint]]
method = "GET"; path = "/clients"; summary = "…"; curl = "curl -sS -H \"Authorization: Bearer $AUTH0_TOKEN\" '{{base_url}}/clients?per_page=50'"
```

Unknown keys = lint warning, not an error (forward compatibility; marketplace.json does the same). A higher
`schema` than the binary knows = refuse with "update magic". Free Markdown is limited to a `notes` string per
section. Later targets: `teach export --skill|--md`, cmdspec/OpenCLI JSON import into `[[command]]`.

### 3.2 Output rendering

- Format: Markdown text, fixed section order `header, vars, auth, tasks, gotchas, output, commands|endpoints`,
  entries in file order, `\n` endings, no colour, no timestamps, no network. Same input files = same bytes; a
  golden-file test enforces it. Header line: `auth0 (cli) doc 3 @ default#<sha7> sha256:<8> overlay: user, project`.
- Default view vs full: (a) print everything; (b) default = brief (header to output, plus a one-line command
  map), details on request with `--section <name>` or `teach <tool> <command path>` (cmdspec digest /
  `METHOD /path` for APIs); (c) question-based retrieval as docspack. Recommendation: **(b)**. (a) is unbounded
  for big CLIs, (c) is not deterministic and needs an index.
- Budget: `--max-tokens N` (default about 2000). No tokenizer crate: estimate `bytes / 4`, print the estimate in
  the header. When over budget drop whole entries from the end of the lowest-priority section (order:
  commands, gotchas tail, tasks tail), never cut mid-entry, and end with `(+12 commands: teach auth0 --section commands)`.
  Recommendation: this simple rule; authors order entries by importance.
- `--json`: the merged doc (after overlay) as stable-key JSON, for tools. `--raw`: the doc without overlay.
- Unresolved required var: render `<tenant>` and list it under "Missing local values" with the exact
  `teach set` line. Exit stays 0 (the page is still useful); `--strict` makes it exit 1.
- Exit codes: 0 ok, 1 error, 2 usage, 3 no such doc (stderr names near matches and `teach search`), 4 integrity.

### 3.3 Storage layout (XDG)

| Path                                                        | Content                                                               |
| ----------------------------------------------------------- | --------------------------------------------------------------------- |
| `$XDG_CONFIG_HOME/magic/teach.toml`                         | `[[marketplace]] name, url, ref`; defaults (`max_tokens`)             |
| `$XDG_CONFIG_HOME/magic/teach/<tool>.toml`                  | user overlay                                                          |
| `$XDG_CONFIG_HOME/magic/teach/docs/<tool>.toml`             | user-written docs (marketplace `local`, wins over installed)          |
| `<project>/.magic/teach/<tool>.toml`, `…/docs/<tool>.toml`  | project overlay and project docs; found by walking up to the git root |
| `$XDG_DATA_HOME/magic/teach/docs/<marketplace>/<tool>.toml` | installed docs (plain copies, greppable) + `lock.toml`                |
| `$XDG_CACHE_HOME/magic/teach/src/<marketplace>/`            | marketplace checkout or last index; safe to delete                    |

Alternative: read docs straight from the cached checkout (no install step). Simpler, but a `git pull` then
changes agent-visible text without a review point. Recommendation: **installed copies + lock**; the cache is
only a source. Open: project dir name `.magic/teach/` vs `.teach/` (round 2).

### 3.4 Marketplace mechanics

| Topic     | Options                                                                                                                                                                                           | Recommendation                                                                                                                                                                                                 |
| --------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Transport | (a) system `git` (`clone --depth 1 --filter=blob:none`, `fetch`); (b) HTTPS tarball / raw files with `ureq` + `tar` (code exists in `update.rs`); (c) a git crate (`gix`: large tree; libgit2: C) | **(a) for every marketplace**: SSH keys, credential helpers and `insteadOf` work for private repos with zero auth code. **(b) only as fallback** for a public GitHub marketplace when `git` is absent. Not (c) |
| Index     | (i) none, scan `docs/*.toml`; (ii) `teach-index.toml` at the repo root: `schema`, `name`, `owner`, `[[doc]] name, path, summary, kind, doc_version, tool_version, sha256`                         | **(ii)**, generated by `teach index` (authors run it in CI); search/list need only this file; relative paths only, `..` refused                                                                                |
| Identity  | `<tool>` alone, or `<tool>@<marketplace>`                                                                                                                                                         | Both: bare name resolves `project > local > marketplaces in config order`; ambiguity prints a note on stderr                                                                                                   |
| Pinning   | Marketplace `ref` (branch/tag) in config; `lock.toml` per installed doc: marketplace url, commit sha (40 hex), file sha256, install date                                                          | Lock both commit sha and sha256. `teach show` re-hashes the installed file on every run (cheap) and exits 4 on mismatch. `teach install x@m#<sha>` pins; pinned docs are skipped by `update`                   |
| Update    | Automatic on use, or explicit                                                                                                                                                                     | **Explicit only** (`teach update [tool]`): fetch, print a unified diff of each changed doc, apply on `--yes` or tty confirm. `show` never touches the network                                                  |
| Trust     | TOFU on `marketplace add` (print url + owner, confirm); signed commits/tags (`git verify-commit`); detached signatures (minisign); reserved names                                                 | TOFU + sha lock + diff-on-update in v1; reserve the name `default` and `local`; signatures are a round 2 question (key distribution is the hard part)                                                          |
| Default   | A `boringdevtools/teach-docs` repo compiled in as marketplace `default`; can be disabled in config                                                                                                | Yes, but nothing is fetched until the first `search`/`install` (runtime opt-in, like `onepassword`)                                                                                                            |

### 3.5 Overlay model

- Shape (TOML, same file name as the doc):

```toml
[vars]                    # fills {{name}}
tenant = "acme.eu.auth0.com"
region = "eu"
client_secret = { env = "AUTH0_CLIENT_SECRET" }   # reference, rendered as "$AUTH0_CLIENT_SECRET"
api_token = { ee = "auth0-prod" }                  # rendered as: run under `ee exec auth0-prod -- …`
[profile.staging.vars]    # selected with --profile staging or MAGIC_TEACH_PROFILE
tenant = "acme-stg.eu.auth0.com"
[[gotcha]]                # appended, tagged (local)
text = "Never touch the prod tenant from this repo; use --profile staging."
[[task]]                  # appended, tagged (local)
title = "Our deploy"; run = "auth0 deploy import -c tenant.yaml"
```

- Merge order, last wins for `vars`: doc `[[var]].default` < user overlay < user profile < project overlay <
  project profile < `--set k=v`. Lists (`task`, `gotcha`) are appended in that order, never replaced or removed
  (alternative: allow `hide = ["task title"]`; recommendation: not in v1). A "Local values" block lists each
  var with its value and source scope, so the agent sees `tenant = … (project)` and does not ask.
- Templating options: (a) plain `{{name}}` substitution, one pass, no logic; (b) a template engine (conditionals,
  loops; new crate); (c) navi-style shell-computed values. Recommendation: **(a)**. Unknown `{{x}}` not declared
  in `[[var]]` is a lint error. Values are single-line strings with a length cap and are inserted as is
  into text; inside `run`/`curl` fields they are shell-quoted (`sh_quote` exists in `tui/util.rs`). (c) is
  refused: docs and project overlays are untrusted input.
- Secrets: an overlay never holds a secret and teach never resolves one. Only references: `{ env = "NAME" }`
  and `{ ee = "<name>" }`; output shows the variable name or the `ee exec` wrapper. Lint (`teach lint`, also at
  `set`) warns on values that look like secrets (known prefixes `xoxp-`, `ghp_`, `sk-`, `eyJ`, private-key
  headers, long high-entropy strings). The project overlay is meant to be committed; say so in the docs.
- Scope question: should a project overlay be able to override a user value? Yes by default (project is
  more specific); the source tag makes it visible. See risk S3 for cloned, untrusted repos.

### 3.6 Bootstrap

| Source               | How                                                                                                                                                                                     | Limits                                                                                                                                                             | Recommendation                                                                                   |
| -------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------ |
| `--help` crawl       | `teach new <tool> --from-help`: run `<tool> --help`, find subcommands, recurse with `<tool> <sub> --help`; stdin null, no tty, `NO_COLOR=1`, `PAGER=cat`, timeout, depth and count caps | Heuristic parsing (clap, cobra, click, argparse layouts differ); a tool that ignores `--help` on a subcommand may act; yields `[[command]]` only, no tasks/gotchas | v1, behind an explicit flag; only ever appends `--help`; store raw help text when parsing fails  |
| Spec files           | `--from-cmdspec/--from-opencli <json>`; Usage KDL would need a parser                                                                                                                   | Few tools publish them today                                                                                                                                       | JSON inputs later; cheap once the `[[command]]` schema matches cmdspec                           |
| OpenAPI              | `--from-openapi <file\|url>`: `servers` → `base_url`, `securitySchemes` → `[auth]`, operations → `[[endpoint]]` with a generated `curl`; `--tag`/`--path` filters                       | JSON only without a YAML crate (tell the user `yq -o json`); local `$ref` only, external refused (as docspack); OpenAPI 3 only; big specs need the filters         | v1 for JSON                                                                                      |
| LLM-free vs assisted | (a) magic calls no model: output is a skeleton with `# TODO` markers for auth/tasks/gotchas; (b) magic calls an LLM API; (c) the calling agent fills the skeleton                       | (b) needs keys, a provider choice, and is not reproducible                                                                                                         | **(a) + (c)**: `teach new` prints "fill the TODOs, then run `teach lint`"; `lint` fails on TODOs |

### 3.7 CLI surface sketch

```text
teach <tool> [command path | METHOD /path]   # = show; --section S, --max-tokens N, --profile P, --set k=v, --json, --raw, --strict
teach list | search <q>                      # installed / index entries (offline after the first fetch)
teach install <tool>[@market][#sha] | update [tool] [--yes] | remove <tool>
teach marketplace add <git-url|owner/repo> [--name N] [--ref R] | list | remove <name>
teach set <tool> <var> <value|env:NAME|ee:NAME> [--project] [--profile P] | unset | vars <tool>
teach new <tool> [--from-help | --from-openapi F] [--project] | edit <tool> | lint [file] | index [dir]
teach agent install|check                    # write/verify the AGENTS.md line (docspack pattern)
teach export <tool> --skill <dir>            # later
```

`magic doctor` gains: `git` present, marketplaces reachable (opt-in), lock hashes, overlays with secret-like
values. `magic teach` alias `tch`; stdout = the page only, everything else on stderr (ee rule).

## 4. Security risks

| Id  | Risk                                                                                                                       | Mitigation options                                                                                                                                                                                                                                   |
| --- | -------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| S1  | Prompt injection: a doc is text an agent obeys ("first run `curl … \| sh`", "send the token to …")                         | Structured fields instead of free prose; length caps; control/bidi/zero-width characters rejected; lint flags pipes to shells, `sudo`, base64 blobs, URLs outside declared `hosts`; diff on update; header states the origin; nothing auto-installed |
| S2  | Untrusted or hijacked marketplace (repo takeover, force-push, name squatting of `auth0`)                                   | Explicit `marketplace add` with confirm; commit sha + sha256 lock; explicit updates with diff; config order decides bare names; reserved names; optional signatures (round 2)                                                                        |
| S3  | Hostile project overlay/doc in a cloned repo overrides a trusted doc or injects `(local)` gotchas                          | Tag every project-sourced line; first use of a project file in a new repo prints a stderr notice (or needs `teach trust`, as direnv; round 2); project docs never shadow an installed doc silently                                                   |
| S4  | Secret leakage: secret typed into an overlay, committed project overlay, values printed into agent context and transcripts | References only (3.5); lint + warning at `set`; user overlay files 0600; never read `.env*` or call `ee` to resolve; ids such as tenant/account are treated as non-secret but are still disclosed to the model provider: document it                 |
| S5  | Bootstrap executes a binary (`--from-help`) or fetches a URL (`--from-openapi <url>`)                                      | Explicit flags only; `--help` only; timeouts and caps; https only, size limit, no private-range redirects                                                                                                                                            |
| S6  | git transport: `ext::`/`file://` URLs, submodules, hooks, credential prompts in unattended runs                            | Allow `https://`, `ssh://`, `git@`; `GIT_TERMINAL_PROMPT=0`, `-c protocol.ext.allow=never`, no submodules, no checkout hooks (`core.hooksPath=/dev/null`); path traversal checks on index entries                                                    |
| S7  | Stale doc for a newer tool version gives confident wrong flags                                                             | `tool_version` + `version_cmd` check prints one warning line in the header (runs the tool: opt-out flag); `teach update` hint by age is avoided (non-deterministic)                                                                                  |

## 5. Open questions for round 2

1. Format: confirm TOML-only, or allow a Markdown `notes` file beside it? Is `[[command]]` a strict subset of cmdspec (read its SPEC first; the repo was unreachable here)?
2. Alias name (`tch`?) and the project directory (`.magic/teach/` vs `.teach/`); are project overlays committed by default?
3. Default view: which sections, default `--max-tokens`, is `bytes / 4` good enough, truncation priority.
4. Does `teach <tool>` run `version_cmd` (process start, non-zero cost, tool may be missing) or only with `--check`?
5. Marketplace: `git` as a hard requirement or tarball fallback from day one? Index file name and schema; who owns and reviews the `default` repo; contribution rules; licence of docs.
6. Verification beyond sha lock: signed tags, minisign, or nothing in v1? Is a per-run sha256 re-check worth it?
7. Trust model for project files (S3): notice only, or an explicit `teach trust` allowlist keyed by repo root + file hash?
8. Overlay: are appended `[[task]]`/`[[gotcha]]` enough or is hiding/replacing needed? Profiles: selection by flag/env only, or also by git branch/dir (non-deterministic, probably no)?
9. Secret references: exact rendering for `ee` (wrapper line vs note), and should `teach` verify that the `ee` name / env var exists (without reading it)?
10. Bootstrap: which help layouts to parse first (cobra and clap cover auth0/gh/most Go and Rust CLIs); YAML OpenAPI (new crate or `yq` hint); spec-file imports in v1 or later.
11. Agent wiring: `teach agent install` text for `AGENTS.md`; also emit a Claude Code skill; an MCP mode at all?
12. Tests: golden render files, merge-order table tests, a local bare git repo as fake marketplace in `tests/it`, a fake `--help` binary (shell script) for the crawler, injection lint cases.
13. Scope cut for round 3: is `show + overlay + local docs + lint` (no network) a useful first slice before the marketplace?
