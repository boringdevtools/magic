# Publishing: marketplaces, install, lock

Sources: `crates/magic/src/cmd/palette/{market,add,plugin_cli,consent}.rs`,
`crates/palette-core/src/host/{registry,hash}.rs`, tests `crates/magic/tests/it/palette_market.rs`.

## Marketplace repo layout

A marketplace is a git repository with `palette-index.toml` at its root. Plugin dirs live wherever
`path` says (convention: `plugins/<name>/`). Each plugin dir contains `plugin.toml` plus its files;
no symlinks, no special files, ≤ 10 000 files, ≤ 64 MiB per file, UTF-8 names.

```text
my-market/
  palette-index.toml
  plugins/
    todo/plugin.toml
    todo/todo.py
```

Working example: [examples/palette-index.toml](examples/palette-index.toml) (paths `quicklinks`,
`stamp`, `todo`), and this repo's own root `palette-index.toml` (`plugins/kaihuman`,
`plugins/links-example`).

## `palette-index.toml`

```toml
schema = 1
name = "my-market"

[[plugin]]
name = "todo" # [a-z0-9-]{1,32}, unique; = plugin.toml name
path = "plugins/todo" # relative, "/"-separated, no "..", ".", empty part, "\" or leading "/"
runtime = "exec" # declarative | exec | bundled; = plugin.toml runtime
summary = "…" # = plugin.toml summary
version = "0.1.0" # = plugin.toml version
sha256 = "<64 lower-case hex>" # dir sha256 of the plugin dir (below)
```

All keys required; unknown keys are errors. `name`, `version`, `summary`, `runtime` must equal the
manifest, else exit 4 (`<path>/plugin.toml: version/summary/runtime differ from the index entry`, or `manifest name is "x"`).

## Dir sha256

`crates/palette-core/src/host/hash.rs` `dir_sha256`: every regular file under the plugin dir, sorted
by `/`-separated relative path (byte order), feeds `<relpath>\0<x|->\0<len>\0<bytes>` into one
sha256 (`x` = owner-executable bit set). Lower-case hex. The exec bit counts: `chmod` changes the hash.

Get it: write any 64-hex placeholder, run `magic palette plugin lint <repo>`, copy the value from
`<repo>/palette-index.toml: <name>: sha256 is <h>, the index says <old>` (exit 4). Or compute it:

```bash
python3 - plugins/todo <<'EOF'
import hashlib, os, sys
root = sys.argv[1]; files = []
for d, _, fs in os.walk(root):
    for f in fs:
        p = os.path.join(d, f); files.append((os.path.relpath(p, root).replace(os.sep, "/"), p))
h = hashlib.sha256()
for rel, p in sorted(files):
    b = open(p, "rb").read(); x = b"x" if os.stat(p).st_mode & 0o100 else b"-"
    h.update(rel.encode() + b"\0" + x + b"\0" + str(len(b)).encode() + b"\0" + b)
print(h.hexdigest())
EOF
```

Re-hash after every change to the plugin dir, then commit. CI check: `magic palette plugin lint .`
in the marketplace repo (exit 4 on a stale hash).

## Marketplace URLs

| form                                               | accepted                                   |
| -------------------------------------------------- | ------------------------------------------ |
| `owner/repo`                                       | yes → `https://github.com/owner/repo.git`  |
| `https://…`, `ssh://…`, `git@host:path`            | yes                                        |
| `http://…`                                         | no: `http:// is not allowed: use https://` |
| `file://…`, `/abs`, `./rel`, `../rel`              | only with `MAGIC_TEACH_ALLOW_FILE=1`       |
| `ext::`, `::`, passwords in the URL, other schemes | no                                         |

Clone: `git clone --depth 1 --no-tags --single-branch [--branch <ref>]` into
`$XDG_CACHE_HOME/magic/palette/src/<market>`; no submodules. Market names `[a-z0-9][a-z0-9-]{0,39}`;
`default`, `local`, `user`, `project` are reserved. `--name` default: the URL's last path part,
lower-cased, `.git` stripped. Default marketplace `default` = `boringdevtools/magic` (ref `main`),
`MAGIC_PALETTE_DEFAULT_URL` overrides it; `default = false` in `palette.toml` turns it off.

## How users install your plugin

Tell them one command: `magic palette plugin add <owner>/<repo>` (add `:<plugin>` when the repo lists
several). It adds your repo as a marketplace, shows the manifest and permissions once, installs,
enables and restarts the daemon. Users who run `magic palette plugin install` + `enable` by hand get
the same result. If your plugin has the same name as an enabled one from another marketplace, or the
same mode prefixes as an enabled bundled plugin (the bundled `kaihuman`), `plugin add` disables the
other one and says so.

## CLI (`magic palette`, alias `pal`)

| command                                                                  | effect                                                                                                                                                                                                                                               |
| ------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `marketplace add <url> [--name N] [--ref R]`                             | clone, show `marketplace <name>` / url / ref / commit / index / plugins, ask, add to `palette.toml` `[[marketplace]]` + lock `[market.<name>]`                                                                                                       |
| `marketplace list`                                                       | one line per market on stdout, tab-separated: name, url, ref (or `HEAD`)                                                                                                                                                                             |
| `marketplace remove <name>`                                              | drops it; installed plugins stay; `remove default` sets `default = false`                                                                                                                                                                            |
| `plugin add <owner/repo>[:<plugin>] [--name N] [--ref R] [--no-restart]` | one step for users: add the marketplace (reused when its URL is configured), show the consent block once, install, enable, restart a running daemon; one plugin in the repo = no `:plugin`, several = exit 2 with the names; unknown plugin = exit 3 |
| `plugin install <name>[@market]`                                         | without `@market`: configured markets in order, then `default`; consent; installs **disabled**                                                                                                                                                       |
| `plugin update [name]`                                                   | re-fetch, consent with a `git diff --no-index` of old vs new; no name = every locked plugin                                                                                                                                                          |
| `plugin remove <name>`                                                   | deletes the dir + lock entry, drops it from `enabled`                                                                                                                                                                                                |
| `plugin enable <name>` / `disable <name>`                                | edits `palette.toml [plugins] enabled`; enable re-checks sha256, manifest, prefix clashes                                                                                                                                                            |
| `plugin list`                                                            | one line per plugin on stdout, tab-separated: name, market, version, `enabled` or `disabled`, `ok` / `changed` / `broken`                                                                                                                            |
| `plugin lint [dir]`                                                      | `plugin.toml` and/or every entry of `palette-index.toml` in `dir` (default `.`)                                                                                                                                                                      |
| `plugin run <name> -- <cmd> [args…]`                                     | run a `[cli]` command (see protocol)                                                                                                                                                                                                                 |

`--yes` / `-y` (for `marketplace` and `plugin`, before `--`) skips the `[y/N]` question. Without it
the question needs a terminal: `needs a terminal or --yes to confirm; nothing written` (exit 1);
"no" = `cancelled; nothing written` (exit 1).

Consent block (stderr) for an install:

```text
todo@market (exec) version 0.1.0: Example exec plugin in Python: …
  runs     python3 ./todo.py (in the plugin dir)
  net      none
  run      none
  secrets  none
  listen   none
  fs       $XDG_DATA_HOME/magic/palette/plugins/todo
  note     permissions are not enforced for this runtime: the plugin runs with your rights
  mode     todo (prefix td)
  url      /tmp/…/market
  commit   55e8eb1…
  sha256   702cbeb…
installed todo@market (disabled)
enable it with: magic palette plugin enable todo
```

Install steps: fetch → index sha256 check → manifest lint (`manifest does not lint`, exit 1) →
index/manifest equality → consent → copy to a temp dir → re-hash (`copied files hash to X, want Y`,
exit 4) → rename into place → write lock.

## Files

| path                                                                | what                                                                                  |
| ------------------------------------------------------------------- | ------------------------------------------------------------------------------------- |
| `$XDG_CONFIG_HOME/magic/palette/palette.toml`                       | `default`, `[[marketplace]] name/url/ref`, `[plugins] enabled = ["todo", "x@market"]` |
| `$XDG_DATA_HOME/magic/palette/plugins/<market>/<name>/`             | installed copy (do not edit: becomes `changed`)                                       |
| `$XDG_DATA_HOME/magic/palette/lock.toml`                            | lock (below)                                                                          |
| `$XDG_CACHE_HOME/magic/palette/src/<market>/`                       | marketplace clone                                                                     |
| `$XDG_{CONFIG,DATA,STATE,CACHE}_HOME/magic/palette/plugins/<name>/` | the plugin's own dirs (`hello.dirs`)                                                  |

```toml
schema = 1

[plugin."todo@market"]
url = "/tmp/…/market"
commit = "<40 hex>"
sha256 = "<64 hex>" # dir_sha256 of the installed dir

[market.market]
url = "/tmp/…/market"
commit = "<40 hex>"
# ref = "main"        # when added with --ref
```

Every plugin start re-hashes the installed dir; a mismatch shows the row
``plugin <name>: files changed, run `magic palette plugin update` ``, `plugin list` says `changed`,
`enable`/`run` exit 4.

## Exit codes

| code | meaning                                                                                     |
| ---- | ------------------------------------------------------------------------------------------- |
| 0    | ok (also "already installed", "is up to date")                                              |
| 1    | error: git failure, lint failure, cancelled, prefix clash, not enabled, market fetch failed |
| 2    | usage: bad flag, bad name, unknown `[cli]` command                                          |
| 3    | not found: `no plugin X in any marketplace`, `X is not installed` (`update`)                |
| 4    | integrity: lock or sha256 mismatch                                                          |

(`magic palette` usage text lists 0, 1, 2, 4; 3 is returned by `market.rs` for not-found.)

## Bundled plugins (in this repo only)

`runtime = "bundled"` runs `magic-palette --plugin <name>`; only names compiled into
`crates/magic-palette/src/main.rs` work (today: `kaihuman`; else exit 2 `no bundled plugin named …`).
To add one: a crate like `crates/palette-kaihuman` with a `pub fn run() -> i32` serving protocol v1
on stdin/stdout (see `palette_kaihuman::plugin::serve`), a match arm in `main.rs`, `plugins/<name>/plugin.toml`,
an entry in the root `palette-index.toml` (test `repo_index_is_current_and_lints` in
`crates/magic/tests/it/palette_market.rs` checks it), and its prefixes in the
`prefixes_unique_builtin_base_kaihuman`-style test in `crates/magic-palette/src/query.rs`.

## Release checklist

- [ ] `plugin.toml` version bumped; index `version`/`summary`/`runtime` equal
- [ ] index `sha256` recomputed; `magic palette plugin lint .` → `ok`
- [ ] committed and pushed; users run `magic palette plugin update <name>`
