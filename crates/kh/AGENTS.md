# kh

Binary `kh` only: args (`src/cli.rs`), context (`src/ctx.rs`), output (`src/out.rs`), one file per
noun (`src/cmd/<noun>.rs`). All logic lives in `crates/palette-kaihuman` (`store/`, `ops/`,
`formats/`, `search.rs`). Plan: `docs/plans/kh-cli-plan.md`.

- Scripts pass `-p kh`; lint `cargo clippy -p kh --all-targets -D warnings`, tests `cargo nextest run -p kh`.
- Frozen after T0: `cli.rs` (noun list, global flags, dispatch), `ctx.rs`, `out.rs`, `main.rs`, exit
  codes. A lane replaces only its own `cmd/<noun>.rs` `Args` + `run` (keep the names) and adds
  `tests/it/<noun>.rs` plus its `mod` line in `tests/it/main.rs`.
- A noun's `Args`: `#[derive(clap::Args)] pub struct Args { #[command(subcommand)] cmd: Verb }`;
  `pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError>`. Writes print one
  `ops::Outcome` with `cx.out.outcome(&o)`; lists print `cx.out.list(&items, &cols)`.
- Store: `cx.store()?` (honours `--dir/--repo/KH_*`, cwd `.kh`, palette.json; wraps `--dry-run`);
  ops context: `cx.op(&*store)` (`KH_NOW` fixes the clock in tests, `--message` override).
- Destructive verbs call `cx.confirm("…")?` (`--yes`, tty `y/N`, else usage error).
- Tests: `tests/it/harness.rs` runs the real binary (`Kh::new()`), fake GitHub from
  `palette-kaihuman/tests/it/fake_github.rs` (`#[path]`), temp local dir. Never the real keyring:
  `KH_TEST_SECRETS=<file>` swaps it for a JSON file (tests only).
- Global flags own `-y -m -q -V -h`: never reuse these shorts in a verb (clap panics in debug).
- `--dry-run`: `cx.store()` returns one `DryRun` per run; its reads do not see its own held-back
  writes, so ops that write then re-read preview from the old content. Verbs that write outside
  the store (config, keyring) must skip the write or refuse `--dry-run`.

## Use cases shared with the palette

`palette-kaihuman/src/ops/<noun>.rs` holds the use cases; a `cmd/<noun>.rs` only parses args and
prints. Palette modes that write call the same ops over `GhStore::new(cx.gh()?)` (ideas mode:
`ops::ideas::{new,log}`, `OpCtx.message` = the palette's commit message). Business nouns: `business
client project btime payment offer draft invoice expense contract vat doc` (ops `business_base`,
`business_docs`; pure rules in `formats/business/`). Gaps and deviations: `docs/agents/project.md`
(bullet `kh`).
