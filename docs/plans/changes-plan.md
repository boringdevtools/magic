# changes (`cg`): git changes TUI (plan)

Goal: check and ship working-tree changes without an IDE. `magic changes` (alias `cg`, argv0 symlink `cg`), run inside a git repo.

## Screen

- Header: repo, branch, upstream `↑ahead ↓behind`, op (`REBASE`/`MERGE`) when one is in progress.
- Left lane (≈ 1/3): changed files vs HEAD: `M A D R U(ntracked) T !(conflict)` + path; untracked dirs expanded (`--untracked-files=all`).
- Right lane: diff of the selected file (`git diff HEAD -- f`; untracked = all added; binary = one line). Colors: `+` ok, `-` danger, `@@` accent, conflict markers warn.
- Footer: key hints for the current mode; one status line (last error/result).
- Draws on /dev/tty with the cascivo-tui theme (`crate::tui::Palette`), like eee. stdout stays empty.

## Keys

| key                         | action                                                                                                                   |
| --------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| `j/k`, `↑/↓`                | select file (left) or scroll (right)                                                                                     |
| `Tab`, `h/l`, `←/→`         | focus lane                                                                                                               |
| `PgUp/PgDn`, `space`, `g/G` | scroll diff                                                                                                              |
| `d`                         | discard selected file (confirm `y`)                                                                                      |
| `D`                         | discard all (confirm `y`)                                                                                                |
| `c`                         | commit all + push: one-line message input, Enter = `add -A`, `commit -m`, `push` (`-u origin <branch>` without upstream) |
| `f` / `s` / `r`             | fetch / sync (`pull --rebase --autostash`) / refresh                                                                     |
| `?`                         | help overlay; `q`, `Esc` quit                                                                                            |

Push rejected because the remote moved: status says so, `s` syncs, then `p` pushes. Sync with conflicts enters conflict mode: list = conflicted files (diff shows markers), `m` take mine, `t` take remote, `e` open `$EDITOR` (TUI suspended), `a` mark resolved after edit, `C` continue (then `p` pushes), `A` abort. Mine/remote are mapped to ours/theirs per op inside the git layer (rebase swaps them).

Status refreshes after every action and every 2 s while idle (poll timeout). git runs with `GIT_TERMINAL_PROMPT=0`, `GIT_EDITOR=true`, stdin null; errors show git's last stderr line. Exit 0 ok, 1 error (not a repo), 2 usage.

## Code (`crates/magic/src/cmd/changes.rs` + `cmd/changes/`)

- `repo.rs` (contract, fixed): types + `Repo` trait. Both lanes code against it.
- `parse.rs` (lane A, pure): `git status --porcelain=v2 --branch -z` → `Status`; diff classification helpers.
- `git.rs` (lane A): `Git { root }` implements `Repo` with `std::process::Command`. Tests: temp repos + bare remote (clone twice for conflicts), skip if `git` missing.
- `app.rs` (lane B, pure): `App` state, `App::key(KeyEvent, &dyn Repo)`; tests with a fake `Repo`.
- `view.rs` (lane B): render `App` into a ratatui `Buffer`; tests with `TestBackend`.
- `changes.rs` (lane B): arg parsing (`--help`), loop, suspend for `$EDITOR`.
- Integration (parent): wire into `main.rs`/install symlink/doctor alias list/README/site, e2e on a temp repo.

## Lanes

- A `claude/changes-git`: `parse.rs`, `git.rs`.
- B `claude/changes-tui`: `app.rs`, `view.rs`, `changes.rs`.
  Both start from `claude/project-thread-vb3s80`; do not edit `repo.rs` (ask the parent). No PR per lane: the parent merges into one PR.
