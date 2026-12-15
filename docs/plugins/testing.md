# Testing a plugin

Four levels, cheapest first. Every command here was run against `docs/plugins/examples/`.

## 1. Lint the manifest

```bash
magic palette plugin lint ./my-plugin       # a dir with plugin.toml → "ok", exit 0
magic palette plugin lint ./my-market       # a dir with palette-index.toml: every plugin + sha256
```

Exit 0 ok, 1 lint errors (one `<file>: error: <at>: <msg>` line each), 4 sha256 differs from the
index. Lint does not check prefix clashes (that happens at `plugin enable`).

## 2. Drive the process by hand (exec plugins)

No palette needed: pipe protocol lines in, read lines out.

```bash
D=$(mktemp -d)
printf '%s\n' \
  "{\"type\":\"hello\",\"v\":1,\"host\":\"manual\",\"locale\":\"en\",\"dirs\":{\"config\":\"$D\",\"data\":\"$D\",\"state\":\"$D\",\"cache\":\"$D\"},\"caps\":[]}" \
  '{"type":"action","id":1,"action":"add","inputs":{"text":"buy milk"}}' \
  '{"type":"query","id":2,"mode":"todo","text":"","submit":false,"main":false}' \
  | python3 docs/plugins/examples/todo/todo.py
```

```text
{"type":"ready","v":1}
{"type":"done","id":1,"toast":"added"}
{"type":"items","id":2,"items":[{"id":"1","title":"buy milk",…}],"more":false,…}
```

Check: one `ready` per `hello`, exactly one terminal message per id, nothing but JSON on stdout.

## 3. Install from a local marketplace, then `query`

Plugins load only through `lock.toml` + `palette.toml [plugins] enabled` (there is no drop-in plugin
dir). Use a throwaway XDG root so your real palette is untouched:

```bash
T=$(mktemp -d)
export HOME=$T/home XDG_CONFIG_HOME=$T/cfg XDG_DATA_HOME=$T/data XDG_STATE_HOME=$T/state XDG_CACHE_HOME=$T/cache
export MAGIC_TEACH_ALLOW_FILE=1                 # allow local paths / file:// marketplace urls
export MAGIC_PALETTE_DEFAULT_URL=$T/no-default  # keep the default marketplace out (fails fast, ignored)

# a marketplace = a git repo with palette-index.toml at its root
mkdir -p $T/market && cp -a docs/plugins/examples/. $T/market/
git -C $T/market init -q -b main && git -C $T/market add -A && git -C $T/market commit -qm init

magic palette plugin lint $T/market                 # ok
magic palette marketplace add $T/market --yes       # name = last path part: "market"
magic palette plugin install todo --yes             # installed todo@market (disabled)
magic palette plugin enable todo                    # enabled todo@market
magic palette plugin list                           # todo  market  0.1.0  enabled  ok

magic palette query --plugins=all --mode td         # rows of the todo mode (5 s limit)
magic palette query --plugins=all --json --mode td  # JSON array of rows
magic palette query --plugins --mode md flexbox     # --plugins = declarative only, nothing started
```

`query` flags: `--mode <id|prefix>` (mode id `todo.todo` or prefix `td`; a prefixed mode is typed as
`>td <text>`), `--json`, `--plugins` (declarative only) / `--plugins=all` (exec + bundled run too:
all are started first and `ready.contribute` engines, assistants and link tools are merged, as in
the daemon; it waits ≤ 2 s for the `ready` lines).
Exit 0 ok, 1 a mode did not answer within 5 s, 2 usage (`unknown mode "x" (modes: …)`). `query`
never presses Enter and runs no effects: test actions with level 2 or 4.

After editing the plugin: commit in `$T/market`, then `magic palette plugin update todo --yes`.
Editing the installed copy instead makes it `changed` (`plugin list`) and every start shows the row
``plugin todo: files changed, run `magic palette plugin update` ``; `plugin update` restores it.

`cli` commands: `magic palette plugin run stamp -- now` (exit = `done.code`; unknown command →
exit 2 `stamp: commands: now`).

Logs: plugin stderr → `$XDG_STATE_HOME/magic/palette/daemon.log` (`[<name>] stderr: …`); with
`magic-palette daemon --debug` (foreground daemon) also redacted `>`/`<` protocol traces.

## 4. Automated tests

- Copy the rig in `crates/palette-core/tests/plugin_examples.rs`: it installs plugins the way
  `plugin install` does (copy to `<data>/plugins/<market>/<name>` + `lock.toml` entry with
  `host::hash::dir_sha256`), loads them with `registry::enabled`, builds modes with `Host::build`,
  then
  - queries through `engine::state::Engine` (`show`, `set_text(">td x")`, `settle`, `all_rows`),
  - calls `Mode::action` / `Mode::preview` with `modes::Sink::pair(id, mode)` and reads answers
    until `msg.is_terminal()`,
  - presses keys: `engine.key("ctrl+shift+d".parse::<PaletteKey>()?)`, checks
    `engine.model().view` (`View::Prompt` for a confirm question).
- Run: `cargo nextest run -p palette-core --test plugin_examples` (or `cargo test -p palette-core
  --test plugin_examples`).
- Bundled (Rust) plugins: test the loop with in-memory input, as
  `crates/palette-kaihuman/tests/it/plugin.rs` does with `palette_kaihuman::plugin::serve`.
- The marketplace CLI itself: `crates/magic/tests/it/palette_market.rs` (bare git repo, `--yes`).

## 5. The real UI

`magic palette demo` (= `magic-palette --mock`) shows the UI with sample data and the bundled
kaihuman plugin only; it does not load your plugins. To see yours, keep the env from step 3 and run
`magic palette toggle` (starts the daemon on a Wayland/X11 session) or `magic-palette daemon --debug`
in a terminal, then type `>td`.

## Checklist

- [ ] `plugin lint` ok, prefix not in `a c h i k m n o s t u v w y z` nor used by another plugin
- [ ] `ready` within 3 s; answers within 10 s (else "not answering" row)
- [ ] one terminal message per id; `cancel` handled (or ignored safely)
- [ ] unknown request types answered with `done`/`error`, not silence
- [ ] effects checked against `hello.caps`; `type_text` only with `[permissions] input = true`
- [ ] `query --plugins=all` shows the expected rows; actions covered by a test
