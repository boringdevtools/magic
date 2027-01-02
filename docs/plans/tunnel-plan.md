# tunnel: a public https address for a local port (design)

**Goal:** the owner's own ngrok: `magic tunnel 3000` prints an https address that works until Ctrl+C. Only the owner opens tunnels; visitors reach that one port and nothing else. Nobody between the visitor and the owner's computer can read what is sent, the relay included.

## Approaches

| Way                                       | Trade-off                                                                                  | Verdict                                  |
| ----------------------------------------- | ------------------------------------------------------------------------------------------ | ---------------------------------------- |
| Relay that passes sealed TLS, on Fly.io   | nobody in between reads anything; about 4 dollars a month, own certificate                 | **built**, chosen by the owner           |
| Worker + Durable Object at Cloudflare     | free; TLS ends at Cloudflare, which can read and change everything                         | first version, replaced before the merge |
| The same, with encryption inside the page | free; works only for own pages in a browser, and who serves the page can change its script | rejected: no webhooks, no programs       |
| Wrapper around `cloudflared`              | less code; TLS ends at Cloudflare too                                                      | rejected                                 |

Non-goals: TCP/UDP, several users, request inspector with replay, custom domains per tunnel.

## Decisions

- D1 Address `<name>.tunnel.<domain>`; the relay finds the computer by the host name in the TLS ClientHello (SNI), the only thing it reads. `relay.tunnel` is the SNI of the owner's computers.
- D2 One wildcard certificate `*.tunnel.<domain>` from Let's Encrypt, proof by DNS. Its key is made on the computer and stays in the ee file `tunnel`. A wildcard, because every certificate is in public lists and the names of tunnels shall not be.
- D3 A CAA record at `tunnel.<domain>` allows only the owner's Let's Encrypt account and only DNS as proof. Without it Fly.io, which owns the address, could get a certificate through http or TLS. Who controls the DNS can change the record; a certificate made so shows in the public lists.
- D4 Computer to relay: TLS 1.3, the relay's own self-signed certificate is pinned, then the token (256 random bits) inside. The relay has only its sha256, compared in constant time. A wrong relay never gets the token.
- D5 Frames: `proto.rs`. One stream per visitor connection, 512 KiB window per stream and direction: a slow visitor holds up the app, not the relay's 256 MB or the other streams.
- D6 No port 80, HSTS in every answer, and 421 for a host that is not this tunnel (browsers reuse a connection for all names of a wildcard).
- D7 Access: random name = 80 bits, no key. `--name` can be guessed, so it is locked unless `--open`. The key is checked on the owner's computer, moves from the address into a `__Host-` cookie, and never reaches the app.
- D8 The client connects to 127.0.0.1 (then ::1) and the given port only; a request cannot name a target. Other hosts are refused at start.
- D9 One run = one random id. A name that is in use is refused unless the same run reconnects or the old connection was silent for 60 s. Ping every 20 s; a jump of the wall clock (sleep) reconnects at once.
- D10 `setup` talks to Fly.io's Machines API and runs Cloudflare's `cf` 1.4.0 from a lock file (`npm ci --ignore-scripts`, temporary folder) for the DNS. It asks first and can be repeated; after an update of the relay it must be repeated. Fly.io's token is not kept. Records that are not from here are never changed.
- D11 The certificate renews itself in the last third of its life while a tunnel is open; an expired one is renewed before sharing. That needs `cf` to be signed in.
- D12 The visitor's address comes from Fly.io's PROXY protocol line and goes to the computer in the frame that opens a stream.
- D13 For other programs (`cospace draw`): `--json --keep-host --while-stdin`.

## What stays visible

Fly.io and the networks in between: the name of the tunnel, IP addresses, times and amounts. DNS servers: the name.

## Tests

- `crates/magic/tests/tunnel/e2e.mjs`: the real relay, a real app and real visitors, with taps on both sides of the relay that must see no readable byte. Started by `tests/it/tunnel.rs`; `TUNNEL_SLOW=1` adds 75 s of idling.
- `setup` against stand-ins for Fly.io and `cf` (`fakes.mjs`); with Pebble, Let's Encrypt's test server, also the certificate: `tests/tunnel/setup.sh`.
- By hand: Chromium over HTTP/2 with a page of 40 pictures, an upload, an event stream, a WebSocket, a redirect and a locked name.

## Not checked

- Anything on the real Fly.io, Cloudflare and Let's Encrypt: the first `setup`, the start of a stopped machine, latency. Only the `--dry-run` of the DNS commands ran.
- macOS; a real sleep of the computer; Safari and Firefox.
