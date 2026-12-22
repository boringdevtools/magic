# vv round 2: super-minimal IDE (plan)

Base (done): `vv` is part of the `magic` binary (`magic vv`, alias `vv`); the `cg` TUI and git layer moved to
`crates/vv/src/changes/` (`Repo` trait, `git::Git`, `app::App`, `view::draw`), `magic changes` re-exports it.

Rules for every lane: no new crates in `Cargo.lock`, no LSP, no config language, no `unsafe`; startup and
typing stay instant (slow work on threads, drained in `App::tick`); the UI never blocks on git. Tests beside
source or in `crates/vv/tests/it/<topic>.rs` (TestBackend). A lane owns its files; in shared files (`app/mod.rs`,
`view.rs`, `vim.rs`) only small hooks. Keys below are fixed: do not take another lane's.

## Lane VIM (`src/app/vim*`, `crates/palette-edit` if needed)

- Counts; operators `d c y > <` with motions `h j k l w b e W B E 0 ^ $ gg G { } % f F t T ; ,`, doubled forms
  (`dd cc yy >> <<`), text objects `iw aw i" a" i' i( a( i[ i{ a{ it ip` (and `` i` ``).
- `D C Y A I J ~ r s S`, `.` repeat, charwise `v` and linewise `V` (with operators, `o`, `u U`), `* #`.
- `gcc` / visual `gc` comment toggle per language; auto-indent on Enter/`o`/`O`; Tab = file's indent unit.
- `:<n>`, `:s` / `:%s` with `g i`, `:noh`, `:set rnu|nornu|wrap|nowrap`.
- System clipboard: yank also copies (wl-copy, xclip, pbcopy, else OSC 52); `"+p` pastes from it.
- Scroll keys `Ctrl-d Ctrl-u Ctrl-f Ctrl-b zz zt zb`; matching bracket highlight.

## Lane GIT (`src/app/git.rs`, `src/changes/`, tree markers)

- Branch, ahead/behind and change count in the status line; tree rows show `M A D R ? !` with colour, parent
  directories get a dot. Status on a thread at start, after save/file op, on a 2 s idle poll while focused.
- Gutter signs (added, changed, removed) for the buffer against HEAD, updated while typing (own line diff).
- `]c` / `[c` next/previous hunk; `Space h` preview hunk, `Space u` revert hunk (undoable buffer edit).
- `Space g`: the `cg` panel inside vv (same `changes::app::App`; Enter/`e` opens the file at its first change,
  Esc/`q` returns; buffers reload after discard/sync). `Space c`: picker over changed files.
- `Space B`: blame of the current line (author, age, subject) in the bottom bar.
- `cg`: `e` on any file (not only conflicts) opens it in vv instead of `$EDITOR` when the latter is unset; stage or
  unstage per file (`Space` toggles; commit takes the staged set when there is one, else all); recent log view (`l`).
- No git repo or no `git` = everything silently off.

## Lane IDE (`src/app/{help,symbols,complete,session,run,replace}.rs`, `picker.rs`, `view.rs` chrome)

- `Space` shows a which-key popup; `?` (tree) / `Space ?` / `F1` full help; start screen without a file:
  logo line, main keys, recent files.
- Buffer tab line when ≥ 2 buffers; `H` / `L` previous/next, `Space x` close (unsaved guard).
- Pickers: preview pane when wide enough, recent files first, `Space s` symbols of the file, `Space S` of the
  project (regex per language on the `hl` langs), `gd` definition of the word under the cursor via that index,
  `gr` references (word grep). `Ctrl-o` / `Ctrl-i` jump list.
- `Ctrl-n` / `Ctrl-p` in insert: completion from words of open buffers + symbols (popup). Auto-close brackets/quotes.
- `Space R` project replace: pattern, replacement, preview list with per-hit toggle, then apply.
- `Space r` run: tasks from package.json scripts, Cargo, Makefile/justfile (or typed command); output pane,
  `path:line[:col]` lines jump with Enter; `:!cmd` does the same.
- Files changed on disk: reload when clean, warn when dirty, refuse to overwrite silently (`:w!`).
- Session: cursor position per file and recent files in `$XDG_STATE_HOME/magic/vv/` (0600, capped).
- Mouse: click places cursor / selects tree row, wheel scrolls.

## Integration

Lanes merge into `claude/dazzling-fermi-wrr2zt`; then docs (`site/pages/docs.md` section, README line), a tmux
check of the real binary, a size check (`magic` ≤ 15.36 MB musl release) and one PR.
