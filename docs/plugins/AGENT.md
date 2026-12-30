# magic-palette plugin contract (read this first)

Condensed from `crates/palette-core/src/{manifest.rs,proto/,host/}` and `crates/magic/src/cmd/palette/`.
Details: [manifest.md](manifest.md), [protocol.md](protocol.md), [testing.md](testing.md),
[publishing.md](publishing.md), [base-mode.md](base-mode.md). Working code: [examples/](examples/README.md).

## Pick a runtime

- Only links / a fixed list → `declarative` (TOML only, no process, host enforces permissions).
- Anything computed → `exec` (any language; JSON lines on stdin/stdout).
- `bundled` / palette-base modes: Rust inside this repo only.

## Plugin dir

```text
<name>/plugin.toml        manifest, ≤ 64 KiB, unknown keys = error
<name>/<code>             exec target; runs with cwd = installed dir
```

No symlinks, no special files. The installed copy lives at
`$XDG_DATA_HOME/magic/palette/plugins/<market>/<name>/`; its sha256 is re-checked before every start.

## plugin.toml essentials

```toml
schema = 1 # must be 1
protocol = 1 # must be 1
name = "my-tool" # [a-z0-9-]{1,32}
version = "0.1.0" # no spaces
summary = "One line ≤ 120"
runtime = "exec" # declarative | exec | bundled
exec = ["python3", "./main.py"] # argv0: sh bash python3 node deno bun, or ./relative/path
# background = false           # true: started with the daemon, tick every 30 s, never idle-stopped
# idle_secs = 300              # stop after N s idle; 0 = never

[permissions] # disclose what you use; enforced for declarative + `input`
net = ["api.example.com"] # hosts
run = ["xdg-open"] # program names for run_background / run_terminal / static `run`
secrets = [] # [a-z0-9._-]{1,64}
fs = ["$XDG_DATA_HOME/magic/palette/plugins/my-tool"] # under $XDG_*_HOME or $HOME/…
# listen = "127.0.0.1"         # loopback only
# input = true                 # required for type_text

[[mode]] # ≤ 40
id = "main" # [a-z0-9-]{1,24}; engine id "my-tool.main"; never rename
prefix = "mt" # [a-z]{1,3}; not a c h i k m n o s t u v w y z; not another plugin's
title = "My tool"
# placeholder = ""  main = false  submit = false  history = false  debounce_ms = 30 (0-500)
# preview = false   frecency = false   multiline = false

[[action]] # global action in root search; not declarative
id = "add"
title = "Add something"
# mode = "main"                # default: first mode

[cli] # magic palette plugin run my-tool -- <cmd> …
commands = ["sync"]
```

Declarative extras per mode: `url` (https, `{query}` in path/query) + `params = [{ key, value,
empty? }]`, or `[[mode.item]]` with `title`, `subtitle?` and exactly one of `url` / `copy` /
`run` (argv0 in `permissions.run`). Check: `magic palette plugin lint <dir>` → `ok`.

## Protocol rules (exec / bundled)

1. One JSON object per line; flush each line; stdout = protocol only; stderr = log
   (`$XDG_STATE_HOME/magic/palette/daemon.log`). Line ≤ 1 MiB (else killed).
2. First host line is `hello`; answer `{"type":"ready","v":1}` within 3 s.
3. Requests with `id`: `query`, `children`, `action`, `preview`, `cli`. Each id gets **exactly one**
   terminal answer: `items` (`more:false`), `prompt`, `detail`, `preview`, `done`, or `error` with `id`.
4. Answer unknown/unused requests with `{"type":"done","id":N}`; never stay silent
   (10 s → "plugin X is not answering" row; it stays above later rows unless you send `replace:true`).
5. `cancel{id}`: the host dropped that id (newer query for the mode); stop work, no answer needed.
6. Ignore `event` (`show`/`hide`/`tick`), `effect_result` you did not ask for, unknown fields.
7. Exit on `shutdown` or stdin EOF (SIGTERM after 2 s, SIGKILL after 4 s).
8. `query.mode` is the manifest mode id (no plugin prefix); `refresh.mode` is the engine id
   `<plugin>.<mode>`.

## Messages

Host → plugin:

```json
{"type":"hello","v":1,"host":"magic-palette/0.1.11","locale":"en","dirs":{"config":"…","data":"…","state":"…","cache":"…"},"caps":["…"]}
{"type":"query","id":3,"mode":"main","text":"abc","submit":false,"main":false}
{"type":"children","id":4,"item":"row-id"}
{"type":"action","id":5,"action":"default","item":"row-id","inputs":{"name":"value"}}
{"type":"preview","id":6,"mode":"main","item":"row-id"}
{"type":"cli","id":1,"argv":["sync","--all"],"tty":true,"cwd":"/home/me"}
{"type":"effect_result","rid":"r1","ok":true,"value":"…"}
{"type":"event","name":"show"}
{"type":"cancel","id":3}
{"type":"shutdown"}
```

(`editor` messages only for `[[view]]` plugins: see protocol.md.)

Plugin → host:

```json
{"type":"ready","v":1}
{"type":"items","id":3,"items":[{"id":"a","title":"A"}],"more":false,"replace":false,"empty_text":"Nothing yet"}
{"type":"prompt","id":5,"title":"New","action":"add","steps":[{"name":"text","label":"Name","kind":"text"}]}
{"type":"detail","id":5,"title":"Info","text":"# Hi","format":"md"}
{"type":"preview","id":6,"item":"a","format":"kv","text":"","kv":[["size","3 KB"]]}
{"type":"done","id":5,"toast":"saved"}
{"type":"error","id":5,"message":"not found"}
{"type":"effect","do":"copy","text":"x","rid":"r1"}
{"type":"cli_out","id":1,"stream":"out","text":"line\n"}
```

`done` after an action: no `toast` → palette hides; `toast` → shown 2 s, list re-queried.
`error` on a query → one red row; on an action → toast. `items` ≤ 500 per id.

## Item fields

`id`* `title`* `subtitle` `icon` `badge{text,tone: ok|warn|bad|info}` `section` `score`
(absent → host fuzzy-ranks title+subtitle; present → your order) `children` (Tab/→ sends
`children`) `actions[{id*,title*,key?,confirm?,destructive?}]` `copy` `url` (with no `actions`:
Enter handled by host, no round trip) `recent` `confirm` (Enter asks first) `preview` `ephemeral`
`image{name|path}`.

Enter on an item without host-handled `url`/`copy` → `action{action:"default", item}`.
Action key / Ctrl+K row → `action{action:<ItemAction.id>, item}`. `confirm` text is asked by the
host (`y` + Enter); the plugin only gets the action if confirmed.

Prompt step kinds: `text` (trimmed), `masked` (never logged), `choice` (`choices[{id,title}]` → id),
`confirm` (`word` must be typed). After the last step: `action{action:prompt.action,
item:prompt.item, inputs:{name:value}}` with a new id.

## Effects

`{"type":"effect","do":…,"rid"?}`; with `rid` you get `effect_result`.

| do                                                               | fields                     | notes                                              |
| ---------------------------------------------------------------- | -------------------------- | -------------------------------------------------- |
| `open_url`                                                       | `url`                      | http/https/mailto                                  |
| `copy`                                                           | `text`, `keep?`, `secret?` | cap `clipboard`                                    |
| `notify`                                                         | `title`, `body`            | cap `notify`                                       |
| `run_terminal`                                                   | `argv`                     | cap `terminal`                                     |
| `run_background`                                                 | `argv`, `notify?`          | result `{code,last_stderr}`                        |
| `secret_get`                                                     | `name`                     | string\|null; keyring `magic-palette/<plugin>`     |
| `secret_set`                                                     | `name`, `label`            | not available to plugins (error); do not send      |
| `save_as`                                                        | `suggested`, `text`        | saved path; never overwrites; failure = `ok:false` |
| `hide` / `set_query{text}` / `refresh{mode}` / `open_view{view}` |                            | host UI                                            |
| `type_text`                                                      | `text`, `how: type\|paste` | cap `type_text` + `permissions.input`              |

Check `hello.caps` before optional features: `confirm`, `preview`, `type_text`, `row_images`
(`CAPS_OPTIONAL`). `magic palette query` runs no effects.

## Test

```bash
magic palette plugin lint ./my-tool
printf '%s\n' '{"type":"hello","v":1}' '{"type":"query","id":1,"mode":"main","text":""}' | python3 my-tool/main.py
# full: local marketplace (MAGIC_TEACH_ALLOW_FILE=1) → install → enable → query, see testing.md
magic palette query --plugins=all --mode mt
```

Automated: copy the rig in `crates/palette-core/tests/plugin_examples.rs`.

## Publish

1. Git repo with `palette-index.toml` at the root:
   `schema = 1`, `name`, `[[plugin]] name path runtime summary version sha256` (equal to the
   manifest; sha256 = dir hash, see publishing.md).
2. `magic palette plugin lint .` → `ok` (exit 4 prints the right sha256).
3. Users: `magic palette marketplace add owner/repo`, `magic palette plugin install my-tool`,
   `magic palette plugin enable my-tool`; later `magic palette plugin update my-tool`.

Exit codes: 0 ok, 1 error, 2 usage, 3 not found, 4 integrity (sha256/lock).

## Done checklist

- [ ] `plugin lint` ok; prefix free (`enable` succeeds)
- [ ] `ready` < 3 s; every id answered once; unknown requests → `done`
- [ ] nothing but JSON lines on stdout
- [ ] caps checked for optional features; permissions declared
- [ ] `query --plugins=all` shows the rows; actions tested (pipe or Rust rig)
- [ ] index entry equal to manifest, sha256 current
