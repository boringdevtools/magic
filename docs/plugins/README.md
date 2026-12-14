# magic-palette plugins

Docs for building, testing and publishing plugins for `magic-palette` (the desktop command palette
in this repo). Agents: read [AGENT.md](AGENT.md) first; it is the whole contract in one page.

| file                            | contents                                                                      |
| ------------------------------- | ----------------------------------------------------------------------------- |
| [AGENT.md](AGENT.md)            | condensed contract: rules, message list, checklists                           |
| [manifest.md](manifest.md)      | `plugin.toml` schema 1: every key, lint rules and error texts                 |
| [protocol.md](protocol.md)      | protocol v1 JSON lines: messages, items, caps, effects, timeouts              |
| [testing.md](testing.md)        | lint, piping by hand, local marketplace + `query`, automated tests            |
| [publishing.md](publishing.md)  | marketplace repo, `palette-index.toml`, sha256, install CLI, lock, exit codes |
| [base-mode.md](base-mode.md)    | in-process Rust mode in `crates/palette-base` (this repo only)                |
| [examples/](examples/README.md) | three working plugins, run by `crates/palette-core/tests/plugin_examples.rs`  |

## Which kind?

| you need                                                               | kind                      | process                          | language                                                     | where                     |
| ---------------------------------------------------------------------- | ------------------------- | -------------------------------- | ------------------------------------------------------------ | ------------------------- |
| search links (`https://…?q={query}`), fixed list of urls/copy/commands | `runtime = "declarative"` | none                             | TOML only                                                    | any marketplace           |
| dynamic rows, files, APIs, actions, preview, prompts, CLI commands     | `runtime = "exec"`        | child, JSON lines                | any (`sh bash python3 node deno bun` or a binary in the dir) | any marketplace           |
| Rust plugin shipped inside `magic-palette` (`--plugin <name>`)         | `runtime = "bundled"`     | child (`magic-palette --plugin`) | Rust                                                         | this repo only (kaihuman) |
| a built-in mode, no plugin machinery                                   | palette-base mode         | none (in-process)                | Rust                                                         | this repo only            |

Declarative cannot have `[[action]]`, `[[view]]`, `[cli]` or `background`. Exec/bundled plugins run with the
user's rights: of their permissions only `input` (for `type_text`) is enforced; the rest is shown at
consent. Declarative plugins only do what the host does for them (static `run` argv0 must be in
`permissions.run`).

## 60-second quickstart (exec plugin)

```bash
mkdir -p hello && cd hello
cat > plugin.toml <<'EOF'
schema = 1
protocol = 1
name = "hello"
version = "0.1.0"
summary = "Says hello"
runtime = "exec"
exec = ["python3", "./main.py"]

[[mode]]
id = "hello"
prefix = "hi"
title = "Hello"
EOF
cat > main.py <<'EOF'
import json, sys
def send(m): print(json.dumps(m), flush=True)
for line in sys.stdin:
    m = json.loads(line)
    t = m["type"]
    if t == "hello":
        send({"type": "ready", "v": 1})
    elif t == "query":
        name = m["text"].strip() or "world"
        send({"type": "items", "id": m["id"], "more": False,
              "items": [{"id": "greet", "title": f"Hello, {name}!", "copy": f"Hello, {name}!"}]})
    elif t in ("action", "children", "preview", "cli"):
        send({"type": "done", "id": m["id"]})
    elif t == "shutdown":
        break
EOF
magic palette plugin lint .                     # ok
printf '%s\n' '{"type":"hello","v":1}' '{"type":"query","id":1,"mode":"hello","text":"you"}' | python3 main.py
```

Then publish it to a git repo with a `palette-index.toml` and install it:
[testing.md](testing.md) step 3 does exactly that with a local marketplace. In the palette: type
`>hi you`, Enter copies the row (host-side, because the item has `copy` and no `actions`).
