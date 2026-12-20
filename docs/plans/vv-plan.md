# vv: tiny terminal file viewer/editor (plan)

Binary `vv [path]` (crate `crates/vv`). Neovim-like feel, a fraction of the weight: no plugins, no config
language, no LSP. Deps: only crates already in `Cargo.lock`. Buffer/undo/find = `palette-edit::Editor`.
UI = `cascivo-tui` 0.2 + ratatui 0.30 (same as `magic` `src/tui`), drawn on the terminal (alt screen).

## Lanes (one branch each, merged into the integration branch, one PR)

Lanes HL, SEARCH, FS run in parallel; each adds files under its own dir + one `pub mod` line in
`src/lib.rs`, tests beside source (`cargo nextest run -p vv`). APP starts after they merge.

### HL: `src/hl/` (pure, no deps)

- `Lang { Ts, Js, Html, Css, Rust, Bash, Json, Toml, Yaml }`, `Lang::from_path(&Path) -> Option<Lang>`
  (extensions, `.tsx/.jsx/.mjs/.cjs`, shebang via `Lang::from_first_line`).
- `Tok { Plain, Keyword, Type, Func, String, Number, Comment, Punct, Tag, Attr, Key, Const }`.
- `Span { start, end, tok }` byte ranges; `State` (Copy + Default + Eq: open block comment/string/
  template/heredoc...) carried line to line; `fn line(lang, &mut State, &str) -> Vec<Span>`.
- `Cache` of per-line start states, invalidated from an edited line on (stop when state re-converges).
- Hand-written lexers (no tree-sitter/syntect). Bench test: 10k mixed lines < 20 ms (release).

### SEARCH: `src/search/` (std + `regex`)

- `walk(root, &WalkOpts) -> Vec<PathBuf>`: skip `.git`, `node_modules`, `target`, hidden (opt), simple
  `.gitignore` lines (names, `*` globs, trailing `/`); cap entries.
- `files(&[PathBuf], query) -> Vec<(score, idx)>`: fuzzy subsequence, basename bonus.
- `grep(root, &GrepOpts{pattern, regex, case}, cancel: &AtomicBool, on_hit)`: UTF-8 text only (NUL in
  first 8 KiB = binary), size cap, `Hit { path, line, col, text }`, max hits; meant to run on a thread.
- `replace` not in scope.

### FS: `src/fsx/` (std only)

- `Tree` over a root: expand/collapse/toggle, `rows() -> Vec<Row{depth, name, path, is_dir, open}>`,
  dirs first then names (case-insensitive), `refresh()` keeps open dirs, `reveal(path)`.
- Ops: `create(parent, name)` (`name/` = dir, nested `a/b/c.rs` ok, refuse existing), `rename(from, to)`
  (refuse overwrite), `delete(path)` (dir recursive), `copy(from, to)`; return `io::Result`, errors
  readable. Path inputs must stay under the root (reject `..` escapes).

### APP: `src/app/` + `src/main.rs` (after merge)

- Layout: tree left (toggle), editor right, status line, one-line prompt/command bar, overlay picker.
- Modes: normal / insert / visual-line light; keys: `hjkl`, `w b`, `gg G`, `0 $`, `i a o O`, `x dd yy p`,
  `u` / `Ctrl-r`, `/` `n N`, `:w :q :q! :wq :e <path>`, `Ctrl-s` save.
- Tree (focus with `Ctrl-h`/`Ctrl-l` or `Tab`): `j k`, `l`/Enter open, `h` collapse/parent, `a` create,
  `r` rename, `d` delete (y/N), `c` copy, `R` refresh, `.` hidden toggle.
- `Space f` fuzzy file picker, `Space /` grep picker (live, cancel on new query, Enter jumps to line),
  `Space b` open buffers, `Space e` toggle tree. Unsaved-change guard on quit/close.
- Highlight via `hl::Cache`; read-only view for binary/oversize (> palette-edit cap) files.
- Integration tests drive `App` with key events + `ratatui::backend::TestBackend` snapshots.
