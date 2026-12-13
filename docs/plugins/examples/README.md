# Example plugins

Three complete plugins plus a marketplace index. This directory is copied into a git repo by
[testing.md](../testing.md) step 3 and installed for real; `crates/palette-core/tests/plugin_examples.rs`
installs and drives every one of them, and fails when `palette-index.toml` is stale.

| dir                       | runtime         | shows                                                                                                                                                                                                           |
| ------------------------- | --------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [quicklinks](quicklinks/) | declarative     | link mode (`>md flexbox` → MDN search), static items with `url`, `copy`, `run` (+ `permissions.run`)                                                                                                            |
| [stamp](stamp/)           | exec, `sh`      | minimal loop without jq: `ready`, `items` with host-handled `copy`, `[cli]` command `now`, `done` for anything else                                                                                             |
| [todo](todo/)             | exec, `python3` | `hello.dirs.data` storage, `preview` (kv), row `actions` with `key`, `confirm` + `destructive`, global `[[action]]` → `prompt` → `action` with `inputs`, `empty_text`, `copy` effect, `done` with/without toast |

## Try one in 30 seconds (no palette)

```bash
printf '%s\n' '{"type":"hello","v":1}' '{"type":"query","id":7,"mode":"stamp","text":""}' \
  | sh docs/plugins/examples/stamp/stamp.sh
```

## Install all three

Follow [testing.md](../testing.md) step 3 (local marketplace, `MAGIC_TEACH_ALLOW_FILE=1`), then:

```bash
for p in quicklinks stamp todo; do
  magic palette plugin install $p --yes && magic palette plugin enable $p
done
magic palette query --plugins=all --mode ts          # three timestamps
magic palette query --plugins --mode md flexbox      # MDN: flexbox
magic palette plugin run stamp -- now                # 2026-…Z
```

In the palette: `>ql` (links), `>md <text>`, `>ts`, `>td`; typing `add a todo` in the root search finds the global action; on a todo,
Ctrl+K shows Toggle done / Delete, Ctrl+Shift+D asks "Delete this todo?" (`y` + Enter).

## Changing an example

Edit, then update its `sha256` in [palette-index.toml](palette-index.toml): run
`cargo test -p palette-core --test plugin_examples` and copy the value from the failure, or use the
snippet in [publishing.md](../publishing.md#dir-sha256). Keep `name`/`version`/`summary`/`runtime`
equal in both files.
