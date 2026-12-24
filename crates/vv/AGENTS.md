# Rust tool

A crate in the root Cargo workspace (`Cargo.toml`, `crates/*`), run by Turborepo through package scripts.

- Scripts always pass `-p <crate>`; never `--workspace` (it would pull in `src-tauri`, which needs webkit2gtk).
- `build` is `cargo build --release -p <crate>`; Turbo caches `$TURBO_ROOT$/target/release/<crate>`.
- Lint is `cargo clippy -D warnings`, format is `cargo fmt --check`, tests run with `cargo nextest`.
- `typecheck` is `cargo check -p <crate> --all-targets`.
- `Cargo.lock` lives at the repo root and is committed; edit dependencies with `cargo add -p <crate>`.
- This is for in-repo tools. For a distributed CLI (npm, GitHub release) use `rust-cli`.
- One integration-test binary per crate: `tests/it/main.rs` with `mod` per topic, not one file per test (each top-level file in `tests/` links its own binary and slows CI).
- Crate graph: split a kitchen-sink crate whose parts change apart; keep proc-macro crates and
  heavy derive deps at the leaves, not in a crate everything depends on. Local rebuilds: set
  `RUSTC_WRAPPER=sccache` if you have it (CI restores `target/` with its cache instead).

## vv

- Plan: `docs/plans/vv-plan.md`. Modules `hl`, `search`, `fsx` are pure/std-only; UI only in `app`.
- `hl` API: `line(Lang, &mut State, &str) -> Vec<Span>` (spans = non-Plain parts only, sorted, char boundaries; `State` is `Copy + Eq`, carries comments/strings/heredoc/HTML/YAML/TOML-multiline across lines). `Cache::new(lang)`, then `edit(line)` / `splice(at, removed, inserted)` + `sync(n_lines, |i| text)` (returns lines relexed; stops on re-convergence) + `spans(idx, text)`. Call `sync` between structural edits.
- `search`: `walk(root,&WalkOpts)` (skips .git/node_modules/target, hidden, simple .gitignore name globs incl. nested; sorted), `files(&[PathBuf], q)` -> `(score, idx)` best first, `grep(root,&GrepOpts,&AtomicBool,on_hit)` (UTF-8 text only, NUL in 8 KiB = binary, size cap, `Hit{path,line(1),col(char,0),text}`; run on a thread, cancel via flag).
- `app` (`src/app/`): `App::new(path)`/`with_clock`, `key(KeyEvent)`, `paste(&str)`, `tick() -> bool` (drains grep/walk threads; main polls 50 ms), `draw(&mut Frame)`. `mod.rs` state + global keys (Ctrl-s/q, Tab/Ctrl-h/l focus unless insert/bar), `vim.rs` + `vim/` modes (normal/insert/visual/visual-line; counts, operators, objects, `.`, `* #`; `parse` pure, `motion` pure, `ops` registers via `set_register`/`register`; `/` `n N`, `:w :w! :q :q! :wq :x :e :!cmd`, `exec_command`; `comment` `ex` `scroll`; hooks `g_prefix`, `bracket_prefix`), `picker.rs` (`Overlay::Picker`: Space f files (walk on a thread), Space / grep (thread per query, cancel flag, 500 hits), Space b buffers), `prompt.rs` (tree a/r/d/c), `buf.rs` (`Buf::run` keeps `hl::Cache` in step; save = create_new temp with the original mode + rename; non-regular/binary/> `MAX_TEXT` = read-only), `view.rs` (grapheme cells via palette-edit). Tests: `tests/it/{app,editor,picker,fileops,review,vim,vimcmd,merge}.rs` (TestBackend).
- `fsx`: `Tree` (lazy rows: dirs first, case-insensitive; `expand/collapse/toggle/refresh/reveal`, hidden off by default) + `create/rename/delete/copy` (free fns take `root`; `Tree` methods wrap them and refresh). Lexical `..` and symlink-escape checks; never overwrite; root can't be renamed/deleted. Source operands confine the parent only (a symlink leaf is the link itself); `Row.is_link` links never expand; copy/rename into itself checked canonically. TOCTOU between check and op remains (no openat).
- Look (plan vv-2 "Lane DESIGN"): every colour comes from the cascivo theme via `app/style.rs` (syntax hues derived in OKLCH, contrast tested over all themes; `NO_COLOR` = modifiers only); every popup is `app/popup.rs`, `cg` (`changes/view.rs`) shares both.
  One accent marks "where am I" (mode block, `▌` selection bar, popup title); the bottom bar takes a row only when it has text; opening a file roots the tree at its git repo.
  Draw paths do no work proportional to file or diff size; lines > 2000 bytes are not highlighted. See it: `bash scripts/vv-screenshots.sh <dir>` (`SCALE=2` → `docs/screenshots/vv`).
- vim hooks: `App::g_prefix` = `gd`/`gr`, `bracket_prefix` = `]c`/`[c`; every yank/delete/paste goes through `set_register(text, linewise, is_yank)` / `register()`. Lanes move the cursor with `goto`/`cur_pos` (char columns, visual-aware) and `record_jump` before far moves; a buffer reloaded from disk goes through `buffer_swapped(i)`.
- Insert mode is one undo group, in which `Cmd::Undo` is ignored: completion replaces its candidate (`complete_with`), never undoes. Auto-pairs and completion are recorded as decided `Ins` values, so `.` and counts type the same text. A click in insert mode splits the undo step and `.` (`insert_pause`/`insert_resume`).
- vim keys: `gcc`/visual `gc` comment; `:N :$ :s :%s :'<,'>s` (vim-magic pattern on `regex`, flags `g i`, `&` `\1`), `:noh`, `:set rnu|nornu|wrap|nowrap`; Ctrl-d/u/f/b, `zz zt zb`.
- Soft wrap is on by default (`Vim::new`; `Space w`, `:set wrap|nowrap`). Arrows and Ctrl-d/u/f/b move by screen row (`vim/select.rs` `row_step`), `j`/`k` by line.
- Selecting (`vim/select.rs`): Shift+arrows/Home/End/PgUp/PgDn and mouse drag end in charwise visual mode (from insert mode too, which they leave); Ctrl-c = `y` + message. `Vim::drag` lives from button down to up, a key or a buffer swap; `drag_tick` scrolls while the pointer rests past the edge.
- Clipboard (`app/clipboard.rs`): yanks and `"+`/`"*` use `App::set_clipboard` (trait `Clipboard`); default is a no-op, `cli.rs` sets `system_clipboard()` and writes `take_escape()` (OSC 52) after each draw.
- IDE lane (`app/{help,symbols,complete,session,run,replace}.rs`): `help::KEYS` is the one key table (which-key + `?`/`F1`; add new keys there). `App::enable_session(dir)` (cli only, so tests never touch `$XDG_STATE_HOME`), `App::mouse`, `Buf::save` refuses a file changed on disk (`overwrite`/`:w!` forces).
  Keys: `Space` s S R r x, `H`/`L`, `gd`/`gr`, `Ctrl-o`/`Ctrl-i` (Tab goes forward only with forward history), insert `Ctrl-n`/`Ctrl-p`, `:!cmd`. Tasks/commands run only on Enter; replace re-checks content before each write.
- Git lane: `app/git.rs` (status and `HEAD` text read on threads, tree marks, gutter, blame; `refresh`, `jump_to_first_hunk`), `app/linediff.rs` (`diff(old, new) -> Vec<Hunk>`, 0-based line ranges).
- Keys: `Space g` panel, `Space c` changed files, `]c` `[c` hunks, `Space h`/`u`/`B` preview, revert, blame. In the panel (as `cg`): `Space` stage (file lane), `l` log, `e` edit, `q` close.
- `app/panel.rs`: one worker thread owns `changes::app::App` + `Git`, the UI draws its last clone. Keys during a job over 300 ms are dropped (never queued onto a confirm); clean buffers reload after each answer, dirty or deleted ones are kept with a message. Tests: `tests/it/{git,panel}.rs`.
