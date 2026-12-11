# slack (`slk`): plan

Agent-first Slack CLI acting as the user (xoxp). Subcommand of the single `magic` binary
(`magic slack`, argv0 alias `slk`), not a separate crate: repo rule "single binary", and
`ureq 3`, `serde`, `toml`, `clap`, `anyhow`, keyring already exist. Skeleton is in
`crates/magic/src/cmd/slack.rs` + `slack/{types,api,auth,post,watch}.rs`.

## Decisions (deviations from the original draft)

- No new crates unless unavoidable (no `ctrlc`, `directories`, `rpassword`, `rcgen`, `tiny_http`,
  `keyring`): signals via existing `nix`, masked input via existing TUI/tty code or plain read,
  XDG paths like `cmd/backup.rs`/`cmd/sync`, keyring via existing `keyring` feature code if reusable.
- OAuth loopback (self-signed https localhost) is dropped for now: cert warning + heavy deps. Login =
  print manifest (+ `https://api.slack.com/apps?new_app=1&manifest_json=<urlencoded>` link), user
  installs app and pastes the xoxp token. Loopback is future work.
- Token chain: `SLACK_USER_TOKEN` env (works with `ee`) → OS keyring (feature `keyring`) → file
  `$XDG_CONFIG_HOME/magic/slack/token` (0600). Only `xoxp-` accepted. Token never in argv/errors/logs.
- Config `$XDG_CONFIG_HOME/magic/slack.toml`: `user_id`, `team_id`, `team`, `interval_secs` (60),
  `[aliases] name = "C…"`. State `$XDG_STATE_HOME/magic/slack/cursors.json` (atomic tmp+rename).
- Base URL override `SLACK_API_URL` (default `https://slack.com/api/`) so tests run against a local
  fake server (std `TcpListener` in `tests/it`), never the real Slack.
- Scopes (user): `chat:write reactions:write channels:history groups:history im:history
  mpim:history channels:read groups:read im:read mpim:read users:read`.
- Agent-first output: `jsonl` when stdout is not a tty, else pretty; `--format` overrides. Errors to
  stderr. Exit codes: 0 ok, 1 error, 2 usage, 3 auth (no/invalid token), 4 rate limited past retries.
- Targets accept `C123`, `C123:1700000000.123456`, `#alias`, `#alias:ts`, and permalinks
  `https://x.slack.com/archives/C123/p1700000000123456[?thread_ts=…]` (pure parser, tested).
- `ts` compared numerically as (secs, micros), never as float.
- Rate limits: HTTP 429 → sleep `Retry-After` (max 3 retries); `ok:false` → error with Slack's
  `error` code. Internal (non-Marketplace, own-workspace) apps keep Tier 3 history limits.

## Session A (branch `claude/slack-core`): api, auth, reply/react/read

- `api.rs`: `Client { base, token }`; `call(method, form) -> serde_json::Value` (POST form, Bearer),
  429/ok handling; `auth_test`, `post_message(ch, thread_ts, text) -> ts`, `add_reaction(ch, ts,
  emoji)` (strip `:`; `already_reacted` = ok), `impl types::Source` with `cursor`/`has_more`
  pagination (history: `oldest`, `inclusive=false`; replies: drop the parent unless ts > oldest).
- `auth.rs`: `login` (manifest + link, paste token, `auth.test`, store token + config), `status`
  (exit 3 if none/invalid), `manifest` (print JSON), `logout`. Shared `token()`, `config()` helpers
  and target parser live here or in `api.rs` (session B imports them after merge).
- `post.rs`: `reply <target-with-thread> [--text T | -]` prints `{"channel","ts"}`;
  `react <target-with-ts> <emoji>`; `read <target> [--limit N] [--format]` prints messages
  oldest first (thread → replies, channel → history).

## Session B (branch `claude/slack-watch`): watch + cursors

Only against `types::Source` (fake in tests); a `client` factory is wired by the integrator.

- `watch <target>... [--interval S] [--once] [--backfill N] [--include-bots] [--exec CMD] [--format]`.
- Cursor store per target key (`C…` / `C…:ts`), atomic write, saved after every emit batch.
- Cold start: no cursor → seed with latest ts (`history limit=1` / last reply), emit nothing unless
  `--backfill N`.
- Filter: drop own `user_id`, drop subtypes except `thread_broadcast` (and `bot_message` with
  `--include-bots`). Emit oldest first, JSONL `{"channel","thread_ts","ts","user","text"}`.
- `--exec CMD`: run `sh -c CMD` per message, JSON on stdin, env `SLACK_CHANNEL SLACK_THREAD_TS
  SLACK_TS SLACK_USER SLACK_TEXT`; failure warns, does not advance past the message? No: advance,
  warn (at-most-once; documented).
- SIGINT/SIGTERM via `nix`: finish batch, save cursors, exit 0.
- Known gap (future): watching a channel does not see new replies in its threads; use thread targets.

## Integration (parent)

Merge A and B into `claude/stoic-mccarthy-vlk3ka`, wire `watch` to `api::Client`, update
`docs/agents/project.md`, one PR.
