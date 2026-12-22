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

## Lane DESIGN (after the first screenshots)

See it: `bash scripts/vv-screenshots.sh <dir>` (PNG of every main screen). Look at the PNGs after each step. One
idea: quiet dark ground, one accent for "where am I", colour only where it carries meaning. All colours come
from the cascivo theme (every theme, `NO_COLOR` and 16-colour terminals must stay readable).

1. Syntax: keyword, type/function, string, number, comment must be five clearly different hues in the default
   theme (accent, info and success look the same there now). Derive missing hues in `style.rs` by rotating the
   accent in a perceptual or HSL space at fixed lightness/contrast (≥ 4.5:1 on the theme background, unit test
   over all themes); punctuation is dimmed, plain identifiers stay foreground.
2. One `popup` helper for picker, hunk, help, which-key, completion, replace, output: rounded border in the
   muted colour, title in the accent, its own surface background, one cell padding, key hints at the bottom
   edge. Nothing of the code behind may touch the text. Picker: full-width selected row, matched characters in
   the accent, directory part muted, count `3/120` right; preview syntax-highlighted.
3. Editor: subtle cursor-line background, current line number bright, others muted, gutter sign as a coloured bar
   (`▎` added green, changed amber, `▁` removed red) between number and text, one empty cell before the text.
4. Tree: selection = surface background plus an accent bar at the left edge; the loud accent fill goes away.
   Directories in the info hue, changed files coloured by state, thin muted separator, indent guides.
5. Status line: mode as a filled block (NORMAL accent, INSERT success, VISUAL warning, TREE muted), then path
   relative to the root with the directory muted, `●` when unsaved; right: `branch ↑1 ↓2 ~3`, language,
   `line:col`, percent. Bottom bar merges into it when idle (no permanently empty last row).
6. Tabs: active tab on the editor background with an accent underline or bar, others muted on the surface.
7. Start screen: centred block (logo in the accent, version, keys in two columns, recent files with number keys).
8. Help and which-key: keys as accent, text muted, help in two or three columns by width, grouped and filterable
   by typing.
9. `cg` panel: same frame style, drop `diff --git/index/---/+++` lines (keep the hunk header muted), added/removed
   lines with a tinted background, syntax colours inside, line numbers, state letters coloured, `↑0 ↓0` hidden.
10. Root: opening a file roots the tree at its git repository (else the file's directory) and reveals the file.
