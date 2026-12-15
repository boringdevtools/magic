# Protocol v1 (JSON lines)

Source of truth: `crates/palette-core/src/proto/{mod,msg,item,effect}.rs`, supervisor
`crates/palette-core/src/host/child.rs`, goldens `crates/palette-core/tests/fixtures/proto/*.jsonl`.

## Transport

- `exec` / `bundled` plugins only (declarative plugins have no process).
- Host → plugin on **stdin**, plugin → host on **stdout**: one JSON object per line, `\n`-terminated,
  tagged by `"type"`. Flush after every line.
- **stderr** = log: appended to `$XDG_STATE_HOME/magic/palette/daemon.log` as `[<plugin>] stderr: <line>`.
  Never write anything but protocol lines to stdout.
- Line limit 1 MiB (`MAX_LINE`): a longer line kills the child (`sent a line of N bytes (limit 1 MiB)`).
- Unknown fields are ignored by both sides; an unknown `type`, non-object or invalid line from the
  plugin is logged (`bad line: …`) and dropped.
- cwd = installed plugin dir; env adds `MAGIC_PALETTE_PLUGIN=<name>`.

## Lifecycle

| step     | rule                                                                                                                                                                |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| start    | lazily on the first request for one of its modes (or at daemon start with `background = true`); the dir sha256 is re-checked against `lock.toml` before every start |
| hello    | first line the host sends; answer `ready` with `v: 1` within **3 s** (`READY_TIMEOUT_MS`) or the start counts as a crash (`did not answer hello within 3 s`)        |
| version  | `ready.v != 1` disables the plugin: `plugin X speaks protocol N, this host speaks 1`                                                                                |
| requests | queued until `ready`, then sent                                                                                                                                     |
| idle     | stopped after `idle_secs` (default 300) without requests; never with `background = true`                                                                            |
| tick     | `event{name:"tick"}` every 30 s while `background = true`                                                                                                           |
| crash    | exit / oversize line: every open request ends with an error row; restart at most once per 60 s (`plugin X crashed; next start in N s`)                              |
| stop     | `shutdown` → SIGTERM after 2 s → SIGKILL after 4 s. Exit on `shutdown` or stdin EOF                                                                                 |

## Requests, ids, terminal messages

- `query`, `children`, `action`, `cli`, `preview` carry `id` (u64). Every id gets **exactly one
  terminal** answer: `items` with `more:false`, `prompt`, `detail`, `done`, `preview`, or `error` with
  `id`. Non-terminal: `items` with `more:true`, `effect`, `cli_out`.
- A newer `query` for the same mode (or a newer `preview`) supersedes the open one: the host sends
  `cancel{id}` for the old id and drops its later answers. You may stop work; no answer is needed.
- Answers for ids the host does not know are logged (`answer for unknown id`) and dropped.
- Soft timeout **10 s** (`SOFT_TIMEOUT_MS`): a request that sent nothing gets a row
  `plugin X is not answering` (sent as `items{more:true}`: the request stays open, but later plain
  `items` are appended below that row; answer slow requests with `replace:true`).
- ≤ 500 items per id in total (`MAX_ITEMS`; extra items are cut); the UI shows a 50-row window.

## Host → plugin

| `type`          | fields                                                                                                                                                            | answer                                             |
| --------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------- |
| `hello`         | `v`:1, `host`:`"magic-palette/<ver>"` or `"magic/<ver>"` (`plugin run`), `locale` (e.g. `en`, `de_DE`), `dirs`:{`config`,`data`,`state`,`cache`}, `caps`:[string] | `ready`                                            |
| `query`         | `id`, `mode` (manifest mode id, no plugin prefix), `text`, `submit`:bool, `main`:bool                                                                             | `items`/`error`/`done`                             |
| `children`      | `id`, `item` (id of a row with `children:true`; Tab or → opens it)                                                                                                | `items`                                            |
| `action`        | `id`, `action` (`"default"` = Enter, an `ItemAction.id`, a `[[action]]` id, or a `prompt.action`), `item`?, `inputs`?:{name:value}                                | `done`/`error`/`prompt`/`detail`/`items` + effects |
| `preview`       | `id`, `mode`, `item`                                                                                                                                              | `preview` (or `error`)                             |
| `cli`           | `id`, `argv`:[string], `tty`:bool, `cwd`                                                                                                                          | `cli_out`… then `done{code}`                       |
| `editor`        | `view`, `event`, `text`?, `key`?, `item`?, `rev`?, `cursor`?                                                                                                      | none (send `editor`)                               |
| `effect_result` | `rid`, `ok`, `value`?, `error`?                                                                                                                                   | none                                               |
| `event`         | `name`: `show` \| `hide` \| `tick`                                                                                                                                | none                                               |
| `cancel`        | `id`                                                                                                                                                              | none                                               |
| `shutdown`      | —                                                                                                                                                                 | exit                                               |

`dirs.<x>` = `$XDG_<X>_HOME/magic/palette/plugins/<name>` (not created for you).

## Plugin → host

| `type`    | fields                                                                                                                                   | terminal          |
| --------- | ---------------------------------------------------------------------------------------------------------------------------------------- | ----------------- |
| `ready`   | `v`:1, `contribute`?:{`engines`,`assistants`,`tools`: [LinkEntry]}                                                                       | —                 |
| `items`   | `id`, `items`:[Item], `more`:bool=false, `replace`:bool=false, `empty_text`?                                                             | when `more:false` |
| `prompt`  | `id`, `title`, `action`, `item`?, `steps`:[PromptStep]                                                                                   | yes               |
| `detail`  | `id`, `title`, `text`, `format`: `plain` \| `md`                                                                                         | yes               |
| `preview` | `id`, `item`, `title`?, `format`: `plain` \| `md` \| `kv`, `text`="" , `kv`?:[[k,v]]                                                     | yes               |
| `done`    | `id`, `code`?:int, `toast`?:string (one line, shown 2 s)                                                                                 | yes               |
| `error`   | `id`?, `message`                                                                                                                         | with `id`         |
| `effect`  | `do` + its fields, `rid`?                                                                                                                | no                |
| `cli_out` | `id`, `stream`: `out` \| `err`, `text`                                                                                                   | no                |
| `editor`  | `view`, `text`?, `status`?, `title`?, `list`?:[Item], `keys`?, `syntax`?, `read_only`?, `placeholder`?, `base_rev`?, `cursor`?, `close`? | —                 |

`items`: `more:true` streams a first batch; `replace:true` drops what this id sent before.
`done` ending an **action**: without `toast` the host hides the palette; with `toast` it shows the
toast (ok tone) and re-queries what the palette shows (no `refresh` needed for the current list).
`error` with `id`: a query shows one row in the bad tone; an action shows a toast
(`<message>`, or `<title> failed` when empty). `error` without `id`: shown as a toast in the bad tone.

## Item

| field       | type                        | meaning                                                                                          |
| ----------- | --------------------------- | ------------------------------------------------------------------------------------------------ |
| `id`        | string (req)                | stable id, sent back in `action.item` / `children.item` / `preview.item`; recents key            |
| `title`     | string (req)                |                                                                                                  |
| `subtitle`  | string                      |                                                                                                  |
| `icon`      | string                      | text drawn in the icon tile (e.g. `★`); default = first letter of the prefix/section             |
| `badge`     | {`text`, `tone`}            | `tone`: `ok` \| `warn` \| `bad` \| `info`                                                        |
| `section`   | string                      | section header above the first row of the section                                                |
| `score`     | number                      | absent = host fuzzy-ranks on title + subtitle; present = your order is kept                      |
| `children`  | bool                        | Tab / → sends `children{item}`                                                                   |
| `actions`   | [ItemAction]                | Ctrl+K actions panel + shortcuts                                                                 |
| `copy`      | string                      | with `url`/`copy` and no `actions`, Enter is handled by the host (copy + hide), no `action` sent |
| `url`       | string                      | same; Enter opens it + hides                                                                     |
| `recent`    | bool                        | remembered in recents and replayed as `action{action:"default", item:id}`                        |
| `confirm`   | string                      | Enter first asks this question (cap `confirm`)                                                   |
| `preview`   | bool                        | the host sends `preview` for this row (cap `preview`)                                            |
| `ephemeral` | bool                        | never recorded in recents or frecency                                                            |
| `image`     | {`name`?, `path`?}          | row image (cap `row_images`; no host announces it yet)                                           |
| `meter`     | {`value`, `mark`?, `tone`?} | right-aligned bar: fill `value` and tick `mark` (0..1, clamped), `tone` colours the fill         |

ItemAction: `id` (req), `title` (req), `key`? (e.g. `ctrl+d`: runs the action without the panel),
`confirm`? (asked first), `destructive`? (listed last, bad tone). The Ctrl+K panel lists the item's
actions in order, then host rows (`Copy` when `copy` differs from `url`, `Open URL` + `Copy URL` with
`url`, `Pin`/`Unpin`), destructive rows last.

## Prompt steps

`{name, label, kind, placeholder?, value?, choices?, word?}`; `kind`:

| kind      | input                              | value sent in `inputs[name]`             |
| --------- | ---------------------------------- | ---------------------------------------- |
| `text`    | free text                          | trimmed text                             |
| `masked`  | dots; never logged (`"***"`)       | text as typed                            |
| `choice`  | pick one of `choices`:[{id,title}] | the chosen `id`                          |
| `confirm` | must type `word`                   | `word` (else `Type “<word>” to confirm`) |

After the last step the host sends `action{action:<prompt.action>, item:<prompt.item>, inputs}` with a
new `id`. Esc cancels (nothing is sent).

## Confirm (cap `confirm`)

`Item.confirm` (Enter) or `ItemAction.confirm` (that action): the host shows a confirm step with the
question, placeholder `y + Enter = yes, Esc = no`; only after `y` + Enter does it send the `action`.
The plugin never sees the question. Without the cap, ask yourself with a `prompt` `confirm` step.

## Preview (cap `preview`)

Mode `preview = true` keeps the split pane; rows opt in with `"preview": true`. When the selection
settles (80 ms) the host sends `preview{id, mode, item}`; answer `preview` with the same `id` and
`item` (otherwise dropped). `text` is cut to 64 KiB. `format`: `plain`, `md` (subset: `#` to `###`,
`-`/`*`/`1.` lists, `**bold**`, `code`, fenced code blocks, `>` quotes, `---` rules, `| k | v |`
tables as key/value rows, links), `kv` (`kv` pairs as a table, `text` adds a paragraph).

## Capabilities (`hello.caps`)

| cap              | means                                          | announced by                                                     |
| ---------------- | ---------------------------------------------- | ---------------------------------------------------------------- |
| `editor`         | `open_view` / `editor` messages work           | daemon, `query`                                                  |
| `editor_builtin` | the built-in editor (extra `editor` fields)    | daemon when `editor` setting is builtin; `query`                 |
| `save_as`        | `save_as` effect                               | daemon, `query`                                                  |
| `secrets`        | `secret_get` / `secret_set`                    | daemon, `query`                                                  |
| `terminal`       | `run_terminal`                                 | daemon, `query`                                                  |
| `notify`         | `notify`                                       | daemon, `query`                                                  |
| `clipboard`      | `copy`                                         | daemon, `query`                                                  |
| `tty`            | `cli` stdin is a terminal (prompts possible)   | `plugin run` when stdin is a tty; daemon and `query` list it too |
| `confirm`        | `Item.confirm` / `ItemAction.confirm` honoured | daemon only                                                      |
| `preview`        | `preview` messages                             | daemon only                                                      |
| `type_text`      | `type_text` effect                             | daemon when wtype or a usable ydotool exists                     |
| `row_images`     | `Item.image`                                   | nobody yet                                                       |

`CAPS_OPTIONAL` = `confirm`, `preview`, `type_text`, `row_images`: check `caps` before relying on
them. `query` (`magic palette query`) runs no effects at all.

## Effects

`{"type":"effect","do":"<name>",…,"rid"?:"<string>"}`. Sent while a request is open, the effect is
tied to the newest open request; otherwise it goes to the daemon as an event. With `rid`, the host
answers `effect_result{rid, ok, value?, error?}`.

| `do`             | fields                                                                                 | result `value`                                                                                                                                                                                                      | needs                                       |
| ---------------- | -------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------- |
| `open_url`       | `url` (http, https, mailto)                                                            | null                                                                                                                                                                                                                | —                                           |
| `copy`           | `text`, `keep`?, `secret`? (hint for clipboard managers; the palette history skips it) | null                                                                                                                                                                                                                | cap `clipboard`                             |
| `notify`         | `title`, `body`                                                                        | null (best effort)                                                                                                                                                                                                  | cap `notify`                                |
| `run_terminal`   | `argv`                                                                                 | null                                                                                                                                                                                                                | cap `terminal`; `permissions.run` (consent) |
| `run_background` | `argv`, `notify`?                                                                      | `{code, last_stderr}` (with `rid`)                                                                                                                                                                                  | `permissions.run` (consent)                 |
| `secret_get`     | `name`                                                                                 | string or null; keyring service `magic-palette/<plugin>`, user `<name>`                                                                                                                                             | cap `secrets`                               |
| `secret_set`     | `name`, `label`                                                                        | not available to plugins: in every context the answer is `secret_set needs permission secrets` (name not in `permissions.secrets`) or `secret_set needs the host masked prompt (not available yet)`; do not send it | built-ins only                              |
| `save_as`        | `suggested`, `text`                                                                    | saved path (string); never overwrites (download dir, `name (2).ext`); a write failure = `ok:false` + `error`                                                                                                        | cap `save_as`                               |
| `hide`           | —                                                                                      | ok                                                                                                                                                                                                                  | —                                           |
| `open_view`      | `view` (a `[[view]]` id)                                                               | ok                                                                                                                                                                                                                  | cap `editor`                                |
| `set_query`      | `text` (replaces the input)                                                            | ok                                                                                                                                                                                                                  | —                                           |
| `refresh`        | `mode` = engine id `<plugin>.<mode>`                                                   | ok; re-queries that mode only while it is the open mode, or while the root search shows and the mode has `main = true`; otherwise nothing                                                                           | —                                           |
| `type_text`      | `text`, `how`: `type` (default) \| `paste`                                             | `{"typed":true}` or `{"typed":false,"copied":true}`                                                                                                                                                                 | cap `type_text` + `permissions.input`       |

Failed effects come back as `ok:false, error:"…"` (only with `rid`; also logged).

## cli

`magic palette plugin run <plugin> -- <cmd> [args…]` (only `[cli] commands`, plugin must be
installed + enabled) starts the plugin itself (no daemon), sends `hello` (caps `["tty"]` when stdin
is a terminal), waits for `ready` (3 s), sends `cli{id:1, argv, tty, cwd}`. Write output as
`cli_out{id, stream:"out"|"err", text}` (verbatim, add `\n` yourself), end with `done{id, code}`
(exit code; `toast` goes to stderr). `error{id}` = exit 1. A `prompt` is asked on /dev/tty and
answered with `action{id:2,…}`.

## editor views (sketch)

`open_view{view}` or `magic palette open <plugin>.<view>` → host sends `editor{view, event:"open"}`;
plugin answers `editor{view, text, title?, status?}` to show the text. Events: `open`, `changed`
(debounced 400 ms, with `text`), `key` (a declared key, with `key` and `text`), `pick` (a row of the
`list` switcher, with `item`), `hidden` (final `text`), `save` (Ctrl+S not declared, built-in editor
only). Built-in-editor-only fields: host `rev`, `cursor`; plugin `keys`, `syntax`, `read_only`,
`placeholder`, `base_rev` (apply `text` only at that revision, else status `kept yours`), `cursor`,
`close`. Reference implementation: `crates/palette-kaihuman/src/braindump/editor.rs`.

## Example exchange

```text
> {"type":"hello","v":1,"host":"magic-palette/0.1.11","locale":"en","dirs":{"config":"…","data":"…","state":"…","cache":"…"},"caps":["editor","save_as","secrets","terminal","notify","clipboard","tty","confirm","preview"]}
< {"type":"ready","v":1}
> {"type":"query","id":3,"mode":"todo","text":"","submit":false,"main":false}
< {"type":"items","id":3,"items":[{"id":"1","title":"buy milk","preview":true}],"more":false}
> {"type":"preview","id":4,"mode":"todo","item":"1"}
< {"type":"preview","id":4,"item":"1","format":"kv","text":"","kv":[["state","open"]]}
> {"type":"action","id":5,"action":"default","item":"1"}
< {"type":"effect","do":"copy","text":"buy milk"}
< {"type":"done","id":5}                      (no toast: the palette hides)
```
