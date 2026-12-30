# plugin.toml (manifest schema 1)

Source of truth: `crates/palette-core/src/manifest.rs` (`Manifest`, `lint`). Every table uses
`deny_unknown_fields`: an unknown key is an error. The file must be ≤ 64 KiB. Check it with
`magic palette plugin lint <dir>` (exit 0 `ok`, 1 lint errors, 4 sha256 mismatch).

## Top level

| key             | type           | req  | default | rule (lint text after `error: <key>:`)                                                                           |
| --------------- | -------------- | ---- | ------- | ---------------------------------------------------------------------------------------------------------------- |
| `schema`        | int            | yes  |         | `1` (`schema N is not supported (want 1)`)                                                                       |
| `protocol`      | int            | yes  |         | `1` (`protocol N is not supported (want 1)`)                                                                     |
| `name`          | string         | yes  |         | `[a-z0-9-]{1,32}`; must equal the index entry `name` and the install dir name                                    |
| `version`       | string         | yes  |         | non-empty, no whitespace (`want a version without spaces, e.g. 0.1.0`)                                           |
| `summary`       | string         | yes  |         | one non-empty line, ≤ 120 chars                                                                                  |
| `runtime`       | string         | yes  |         | `declarative` \| `exec` \| `bundled`                                                                             |
| `exec`          | string array   | exec | `[]`    | only for `exec` (`only for runtime = "exec"`); argv0 rules below                                                 |
| `background`    | bool           | no   | `false` | start with the daemon, never idle-stopped, gets `event tick` every 30 s; not for declarative                     |
| `idle_secs`     | int            | no   | `300`   | stop the child after this many seconds without requests; `0` = never; ignored (warning) with `background = true` |
| `min_palette`   | string         | no   |         | stored, not checked by lint                                                                                      |
| `[permissions]` | table          | no   | empty   | see below                                                                                                        |
| `[[mode]]`      | array of table | no   | `[]`    | ≤ 40 modes                                                                                                       |
| `[[action]]`    | array of table | no   | `[]`    | not for declarative                                                                                              |
| `[[view]]`      | array of table | no   | `[]`    | not for declarative                                                                                              |
| `[cli]`         | table          | no   |         | non-empty `commands` not for declarative                                                                         |

### `exec[0]` (argv0)

- One of `sh`, `bash`, `python3`, `node`, `deno`, `bun` (looked up on `PATH`), or
- a path relative to the plugin dir: `./bin/x` or `bin/x` (must contain `/` or start with `./`).
- Errors: `"x" would be looked up on PATH; write ./x or use one of sh bash python3 node deno bun`;
  absolute / `~` / `\`: `must be relative to the plugin dir (./bin/x) or one of …`; `..` or empty
  part: `must stay inside the plugin dir`.
- The child runs with cwd = the installed plugin dir, so `exec = ["python3", "./main.py"]` works.
  A relative argv0 is joined to the plugin dir (it needs the exec bit; the bit is part of the dir
  sha256).

## `[permissions]`

| key       | type         | rule                                                                                                                          | enforced                                                                                   |
| --------- | ------------ | ----------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| `net`     | string array | host names: lower-case, digits, `-`, `.`; no scheme, port, path, wildcard                                                     | shown at consent only                                                                      |
| `run`     | string array | program names `[A-Za-z0-9._+-]{1,64}`, no path                                                                                | declarative: static item `run` argv0 must be listed (lint + runtime); others: consent only |
| `secrets` | string array | `[a-z0-9._-]{1,64}`                                                                                                           | `secret_set` is not available to plugins yet (see protocol); listed at consent             |
| `listen`  | string       | `127.0.0.1`, `::1` or `localhost` (`loopback only (127.0.0.1)`)                                                               | consent only                                                                               |
| `fs`      | string array | starts with `$XDG_CONFIG_HOME`, `$XDG_DATA_HOME`, `$XDG_STATE_HOME`, `$XDG_CACHE_HOME` or `$HOME/`; not bare `$HOME`; no `..` | consent only                                                                               |
| `input`   | bool         | `true` = may send `type_text`                                                                                                 | yes: without it `type_text` gets `type_text needs permission input`                        |

Exec and bundled plugins run with the user's rights; consent prints `note permissions are not
enforced for this runtime: the plugin runs with your rights`. Declare what you use anyway: it is
what the user approves.

## `[[mode]]`

| key             | type   | default | rule                                                                                                   |
| --------------- | ------ | ------- | ------------------------------------------------------------------------------------------------------ |
| `id`            | string |         | `[a-z0-9-]{1,24}`, unique in the plugin; engine id = `<plugin>.<id>`; never rename (recents, pins)     |
| `prefix`        | string |         | `[a-z]{1,3}`, unique in the plugin; typed as `>prefix text`; must not clash (below)                    |
| `title`         | string |         | non-empty; section header and help row                                                                 |
| `placeholder`   | string | `""`    | input placeholder inside the mode                                                                      |
| `main`          | bool   | `false` | also queried for the unprefixed root search (`query.main = true`)                                      |
| `submit`        | bool   | `false` | query only on Enter (`query.submit = true`), not per keystroke                                         |
| `history`       | bool   | `false` | the mode lists items for the empty query                                                               |
| `debounce_ms`   | int    | `30`    | 0-500; delay before a keystroke becomes a `query`                                                      |
| `preview`       | bool   | `false` | reserve the split preview pane for the whole mode (items still opt in with `item.preview`)             |
| `multiline`     | bool   | `false` | the text may have several lines (Shift+Enter, paste); `query.text` then holds `\n`                     |
| `frecency`      | bool   | `false` | rows that carry `score` may be reordered by usage (rows without `score` are always ranked by the host) |
| `url`           | string |         | declarative only: link mode (see below)                                                                |
| `params`        | array  | `[]`    | `[{ key, value, empty? }]`; needs `url`; `key` non-empty                                               |
| `[[mode.item]]` | array  | `[]`    | declarative only: static items; ≤ 500 over all modes                                                   |

Prefix clash: `magic palette plugin enable` refuses a prefix used by a built-in
(`RESERVED_PREFIXES` in `crates/palette-core/src/modes/mod.rs`: `a c h i k m n o s t u v w y z`) or
by another enabled plugin: `<plugin>: error: mode[i].prefix: prefix "s" is taken by built-in`, then
`<plugin> not enabled: prefix clash` (exit 1). `plugin lint` does not check clashes. Prefixes used
by the bundled kaihuman plugin: `b p r g gw f x d q j id`; by `plugins/links-example`: `gh cr dk`.

### Declarative link mode (`url`)

- `url` must start with `https://` (`http://` only for `localhost` / `127.0.0.1`), have a host, no
  whitespace; `{query}` only in path or query string (not host, user info or fragment).
- Errors: `must start with https:// (or http://localhost)`, `http:// only for localhost; use https://`,
  `no host`, `{query} (and user info) may only appear in the path or query`,
  `{query} may only appear in the path or query, not the fragment`, `contains whitespace`.
- Warning: `{query} appears neither in url nor in params`.
- The mode answers one row `"<title>: <text>"` (or `<title>` for empty text; nothing in the root
  search for empty text). Enter opens the URL. Filling (`crates/palette-core/src/link.rs`):
  `{query}` in the path = `encodeURIComponent` (`%20`), in the query string = form encoding (`+`);
  `params` are appended as `key=value` form-encoded with `{query}` replaced by the trimmed text;
  `empty` replaces the whole value when nothing is typed.
- A link mode has no `[[mode.item]]` (`a link mode (url) has no static items`).

### Declarative static items (`[[mode.item]]`)

| key        | type         | rule                                                                                 |
| ---------- | ------------ | ------------------------------------------------------------------------------------ |
| `title`    | string       | non-empty                                                                            |
| `subtitle` | string       | optional                                                                             |
| `url`      | string       | same URL rules as above; Enter opens it                                              |
| `copy`     | string       | Enter copies it                                                                      |
| `run`      | string array | Enter runs `run_background` with `notify = true`; argv0 must be in `permissions.run` |

Exactly one of `url`, `copy`, `run` (`want exactly one of url, copy, run`). Item ids are `i0`, `i1`,
… in file order. The host fuzzy-filters them on title + subtitle. A declarative mode needs `url` or
items (`a declarative mode needs url or [[mode.item]]`).

## `[[action]]` (global actions)

| key     | type   | rule                                                                                   |
| ------- | ------ | -------------------------------------------------------------------------------------- |
| `id`    | string | `[a-z0-9-]{1,24}`, unique                                                              |
| `title` | string | non-empty; listed in the root search                                                   |
| `mode`  | string | optional; a mode `id` of this plugin (`no mode with id "x"`); default = the first mode |

Choosing one sends `action{action:<id>}` without `item` to that mode. Answer with `prompt` to
collect input, or `done`.

## `[[view]]` (editor windows)

| key      | type         | default | rule                                                                                                                          |
| -------- | ------------ | ------- | ----------------------------------------------------------------------------------------------------------------------------- |
| `id`     | string       |         | `[a-z0-9-]{1,24}`, unique; opened as `<plugin>.<id>` (`magic palette open`)                                                   |
| `kind`   | string       |         | `editor`                                                                                                                      |
| `keys`   | string array | `[]`    | key specs sent as `editor{event:"key"}`: `ctrl`/`alt`/`shift`/`super` + `+` + one key name or ASCII char, e.g. `ctrl+shift+s` |
| `window` | table        |         | `{ title, width, height }`; title non-empty (float rules match it), 200-4000 px                                               |
| `syntax` | string       | `plain` | `plain` \| `markdown` (built-in editor)                                                                                       |
| `wrap`   | bool         | `true`  | soft wrap (built-in editor)                                                                                                   |

## `[cli]`

`commands = ["name", …]`, each `[a-z0-9-]{1,32}`, unique. `magic palette plugin run <plugin> --
<command> [args…]` sends `cli{argv}` (see protocol). Other first words exit 2 with
`<plugin>: commands: <list|none>`.

## Lint error format

`<file>: error: <at>: <msg>` per issue (`warning:` for warnings), e.g.
`error: mode[0].prefix: want [a-z]{1,3}`, `error: exec[0]: …`, `error: permissions.fs[0]: no ..`.
Warnings do not fail `load`; errors do. A plugin that fails lint at start shows one row
`plugin <name>: <issues joined by "; ">`.

## Minimal manifests

```toml
# declarative
schema = 1
protocol = 1
name = "my-links"
version = "0.1.0"
summary = "Search example.com"
runtime = "declarative"
[permissions]
net = ["example.com"]
[[mode]]
id = "ex"
prefix = "ex"
title = "Example"
url = "https://example.com/search"
params = [{ key = "q", value = "{query}" }]
```

```toml
# exec
schema = 1
protocol = 1
name = "my-tool"
version = "0.1.0"
summary = "Does one thing"
runtime = "exec"
exec = ["python3", "./main.py"]
[[mode]]
id = "main"
prefix = "mt"
title = "My tool"
```

Complete, tested examples: [examples/](examples/README.md).
