# teach, round 4: market overlays, list vars, `teach guide`

Builds on teach-3-plan.md (S1-S3 shipped). Three features, one PR. Pure modules stay pure.

## A. Marketplace-distributed overlays

Repo layout: a marketplace may ship `overlays/<tool>.toml` (same format as a user overlay). The doc
may live in this or any other marketplace (or be local).

`teach-index.toml` (schema stays 1; additive, older magic ignores the key):

```toml
[[overlay]]
name = "auth0"                 # tool; valid_doc_name, unique among overlays
path = "overlays/auth0.toml"   # valid_doc_path
sha256 = "<64 hex>"
```

`lock.toml` (schema 1, additive): `[overlay."auth0@acme"]` with the same fields as `[doc.*]`
(`url`, `commit`, `sha256`, `pinned`). Installed copy:
`$XDG_DATA_HOME/magic/teach/overlays/<market>/<tool>.toml`.

Commands (no new flag):
- `tch install <tool>@<market>`: installs the doc if the index lists it, and the overlay if listed;
  both in one consent (summary + diff for each, one `y/N`). Overlay only: the overlay is checked
  with `overlay::parse` against the doc `resolve(tool)` would show (local or installed, any market);
  no doc → exit 3 `install the doc first`. Bare `tch install <tool>` (no market) installs the doc as
  today plus that market's overlay if listed; it never pulls overlays from other markets.
- `#<sha40>` pin applies to both. `update` refreshes overlays like docs (pinned skipped).
- `remove <tool>@<market>` removes doc and overlay from that market; `installed_markets` counts both.
- `index [dir]` also collects `overlays/*.toml` (regular files, no symlinks): checked against the
  doc of the same repo when present, else shape-only (`overlay::parse_shape`: var names valid,
  plain values charset + token prefixes, refs valid, lists valid, caps).
- Repo reads: same rules as docs (no symlink on the path, sha256 = index else exit 4, ≤ 1 MiB).
- `RESERVED_MARKETS` gains `user`, `project` (tags would be ambiguous).

Show: every installed overlay for the tool (markets in resolution order: config order, `default`
last) is read with the lock sha256 check (mismatch exit 4, missing file exit 4) and parsed against
the shown doc (violation exit 1, names the file, suggests `tch remove <tool>@<market>`).
Merge order: doc default < market overlays (first in resolution order wins) < user < project.
Lists (tasks/gotchas): doc, markets (in order), user, project. Scope `Market(name)` renders as
`(<market>)` (vars and list tags); header `overlay: acme, user, project` (markets first).
Secret rules unchanged (references only, token-like plain values rejected). Overlay caps stay 5
tasks / 5 gotchas per overlay (3 scopes already allow 15 extra lines; no evidence for more).
`tch lint overlays/<tool>.toml`: against `resolve(tool)` if any, else shape-only + one warning.

## B. List vars

Doc:

```toml
[[var]]
name = "tenants"
kind = "list"                  # "string" (default) | "list"
description = "Auth0 tenants"
```

Overlay value (array of tables, replaces lower scopes whole, no append):

```toml
[vars]
tenants = [
  { name = "acme-prod", value = "acme-prod.eu.auth0.com", note = "read-only", env = "ACME_PROD_SECRET" },
  { name = "acme-dev", value = "acme-dev.eu.auth0.com" },
]
```

Entry keys: `name` (required, `[a-z0-9][a-z0-9._-]{0,39}`, unique), `value` (required, plain
charset + token prefixes rejected), `note` (optional, `string_problem`, ≤ 120 bytes), `env`
(optional reference, `[A-Z_][A-Z0-9_]*`, rendered `$ENV`). Other keys: error. ≤ 20 entries;
empty list allowed (= explicitly none).

Lint (doc): `kind` must be `string`|`list`; a list var must not be `secret`, must not have
`default`; `{{list_var}}` in any field = error (lists are never substituted); ≤ 4 list vars
(counted in the 12 var cap). Overlay: a list var takes only an array; a string var never an array.

Render, under `## Local values`, after scalar lines and MISSING lines, one block per list var with
a value:

```
### tenants (user): Auth0 tenants
- acme-prod = acme-prod.eu.auth0.com | env $ACME_PROD_SECRET | read-only
- acme-dev = acme-dev.eu.auth0.com
```

Empty list: `### tenants (user): Auth0 tenants` + `- (none)`. Missing: the usual MISSING line with
example `tenants = [{ name = "...", value = "..." }]`. `--section vars` includes the blocks.

## C. `magic teach guide`

Agent-facing authoring page on stdout (≤ ~120 lines): file locations, doc schema fields (top keys
+ sub-keys per table), caps, string rule, name/var regexes, plain charset, token prefixes, secret
syntax, list vars, overlays (scopes, merge order, caps, market overlays), minimal doc example,
workflow (`new` → edit → `lint` → `index` → `marketplace add` / `install`), exit codes.
Generated from the constants lint uses: doc.rs exports `TOP_KEYS`, `SUB_KEYS` (table/array keys),
`CAPS` (`(what, max)` used by `lint` itself), `MAX_BYTES`, `MAX_STRING`, `METHODS`; overlay.rs
exports `TOKEN_PREFIXES`, `MAX_LIST`, `MAX_LIST_ENTRIES`, `PLAIN_CHARSET`. Lint must read the same
constants (no literal caps left in `lint`). `guide` joins `RESERVED` and args (`guide` takes no
argument). `AGENT_LINE` gains: ` To write a doc: "magic teach guide".`
Tests: golden `tests/fixtures/teach/guide.txt`; every `TOP_KEYS`/`SUB_KEYS` key and every cap number
appears; the minimal example in the guide lints clean (`doc::lint`).

## Waves (implementer subagents, sonnet; reviewer after each wave)

1. In parallel, disjoint files:
   - W1-B list vars: `types.rs` (Var `kind`, `VarValue::List`, `ListEntry`), `doc.rs` lint,
     `overlay.rs` (list parse, `parse_shape`), `render.rs` list block; fixtures + unit tests.
   - W1-A market plumbing: `index.rs` (IndexOverlay, Lock.overlay, reserved names), `store.rs`
     (installed overlay path/list/read with sha check), `market.rs` (index/install/update/remove),
     tests in `tests/it/teach_market.rs` (doc in `default`-like repo, overlay in `acme` repo).
2. In parallel:
   - W2-A show: `Scope::Market`, `overlay::merge` with market overlays, `render` tags/header,
     `teach.rs` show + lint_overlay, `index` shape check via `overlay::parse_shape`; integration test.
   - W2-C guide: `guide.rs`, constants refactor in `doc.rs`/`overlay.rs` (exports only), `args.rs`,
     `types.rs` RESERVED, `teach.rs` (mod, dispatch arm, AGENT_LINE only).
3. Docs (me): `site/pages/docs.md` (#teach), `docs/agents/project.md`, final checks.

Acceptance: `cargo test -p magic`, `cargo clippy -p magic --all-targets -- -D warnings`,
`pnpm check` green.

Unverified by design: real private marketplaces over ssh/https (tests use local bare repos).
