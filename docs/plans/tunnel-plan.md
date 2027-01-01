# tunnel: a public https address for a local port (design)

**Goal:** the owner's own ngrok: `magic tunnel 3000` prints an https address that works until Ctrl+C. Only the owner opens tunnels; visitors reach that one port and nothing else.

## Approaches

| Way                                                | Trade-off                                                                              | Verdict                      |
| -------------------------------------------------- | -------------------------------------------------------------------------------------- | ---------------------------- |
| Own relay: Worker + Durable Object, client in Rust | no server, free plan is enough, one binary; own protocol                               | **built**                    |
| Wrapper around `cloudflared`                       | less code; a second program, a DNS record per tunnel or random trycloudflare.com names | rejected: not an own service |
| Relay on a small server (Fly.io, VPS)              | raw TCP too; a machine to pay, patch and watch                                         | later, only if TCP is needed |

Non-goals: TCP/UDP, several users, request inspector with replay, custom domains per tunnel.

## Decisions

- D1 Address `<name>-tunnel.<domain>`, one level deep: Cloudflare's free certificate covers `*.<domain>` only, and the route `*-tunnel.<domain>/*` cannot catch a name that is used for something else. `relay-tunnel` is the owner's side. DNS: one proxied `*.<domain>` `AAAA 100::`, created only if there is no wildcard; an unproxied one is an error, never changed.
- D2 One Durable Object per name holds one WebSocket of the owner's computer. WebSockets use the hibernation API (an idle tunnel costs nothing); HTTP streams live in memory. The relay stores and logs nothing (`observability` off).
- D3 Token: 256 random bits, ee file `tunnel` (`MAGIC_TUNNEL_TOKEN=…`); the Worker has only the sha256 (secret `TOKEN_SHA256`), compared in constant time. Without a token `relay-tunnel` answers like an unused name.
- D4 Frames: `proto.rs`. Flow control per stream and direction (1 MiB window, `Credit`): a slow visitor holds up the app, not the relay's 128 MB or the other streams. Sockets have no window on the way to the visitor (Workers give no such signal); to the app 4 MiB may wait, then the socket ends with 1013.
- D5 Access: random name = 80 bits, no key. `--name` can be guessed, so it is locked unless `--open`. The key is checked on the owner's computer, moves from the address into a `__Host-` cookie, and never reaches the app.
- D6 The client connects to 127.0.0.1 (then ::1) and the given port only; a request cannot name a target. Other hosts are refused at start.
- D7 One run = one random id. A name that is in use is refused (409) unless the same run reconnects or the old connection was silent for 60 s. Ping every 20 s, answered by the runtime without waking the object; a jump of the wall clock (sleep) reconnects at once.
- D8 `setup` runs Cloudflare's `cf` 1.4.0 from a lock file, `npm ci --ignore-scripts`, in a temporary folder. It asks first and can be repeated; after an update of the relay it must be repeated (`/status` has a version).
- D9 For other programs (`cospace draw`): `--json --keep-host --while-stdin`.
- New crates: `tokio-tungstenite`, `hyper` (client, http1), `http-body-util`; `tokio` is no longer optional.

## Tests

`crates/magic/tests/tunnel/e2e.mjs` runs the real relay in workerd (miniflare) with a real app and real visitors; `tests/it/tunnel.rs` starts it (needs `pnpm install` and node; required in CI). `--slow` adds 75 s of idling.

## Not checked

- Anything on Cloudflare itself: the first `setup`, route and wildcard DNS, latency, limits. Only `cf deploy --dry-run` and the `--dry-run` of the DNS commands ran.
- A visitor who leaves while the app sends nothing: workerd notices it at the next write. Cloudflare documents that `request.signal` fires at once.
- macOS; a real sleep of the computer.
