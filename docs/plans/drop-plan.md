# drop: iPhone -> Linux file transfer over HTTPS (design + plan)

> For agentic workers: use superpowers:subagent-driven-development; test first; one commit per task.

**Goal:** iOS Share -> Shortcut "Send to Linux" -> the file is in `~/Downloads`; nobody on the network can read it. No iOS app.

## Approaches

| Way                           | Trade-off                                          | Verdict                      |
| ----------------------------- | -------------------------------------------------- | ---------------------------- |
| HTTPS receiver + iOS Shortcut | one manual setup, same network, no device list     | **picked by the owner**      |
| Real AirDrop through `owly`   | few Wi-Fi cards, sender cannot verify the receiver | later, only if the card fits |
| LocalSend / Taildrop          | nothing to build; extra app (and account)          | named in the docs            |

Non-goals: plain HTTP (no fallback, no flag), sending to the phone, resume, own iOS app, AirDrop.

Limit to state in the docs: phone and Linux see the plaintext; at rest only disk encryption and file modes protect it.

## Decisions (global constraints)

- D1 CLI: `magic drop` = `run`; `setup [--host NAME|IP]... [--force]`, `key` (new key, old one dead at once), `install [--force]`, `uninstall`, `status`, `config`. Exit 0 ok, 1 error, 2 usage. Key and QR go to stdout only on `setup`/`key`.
- D2 Config `$XDG_CONFIG_HOME/magic/drop.toml`, bad value = one stderr line + default: `dir` (`~/Downloads`), `port` (53318), `max_mb` (4096), `notify` (true).
- D3 State `$XDG_STATE_HOME/magic/drop/` (0700; files 0600): `ca.der`, `cert.pem` (leaf + CA), `key.pem` (leaf), `auth` (sha256 hex of the key).
- D4 Certificate: one-shot CA (rcgen) signs one leaf, CA private key never touches disk and is dropped (zeroized where the API allows). CA: path length 0, name constraints permit only the setup names; **with no IP name, all IPv4 and IPv6 are excluded** (a DNS-only permit leaves IPs open). Leaf: SAN = `<hostname>.local` + `--host`, EKU serverAuth, 820 days (iOS limit for user CAs: 825). `setup` without `--force` keeps a valid certificate.
- D5 TLS 1.3 only, rustls + ring (already linked by ureq). New crates: `rcgen` only; `rustls`, `httparse`, `rustls-pki-types` become direct.
- D6 Key: 128 random bits, base32 lowercase, only the hash is stored; sent as header `X-Drop-Key`; compared in constant time; `auth` is read per request, so rotation needs no restart.
- D7 Routes: `GET /ca.crt` (no key; public; `application/x-x509-ca-cert`; opened once in Safari past the warning, then the SHA-256 fingerprint is compared by eye), `POST /drop` (key; `multipart/form-data`, any field name, one or more files). Anything else 404. No version banner.
- D8 Order: headers (≤ 16 KiB, ≤ 64 headers, 10 s in total incl. handshake) -> peer check -> throttle -> key -> body. No body byte is read before the key is right. Both `Content-Length` and `chunked`; both at once, or two lengths = 400. `Expect: 100-continue` answered after the key.
- D9 Peers: loopback, RFC 1918, link-local, ULA, 100.64/10 (Tailscale), v4-mapped forms of these; listener IPv4 only (a phone with a public IPv6 address would connect, be refused and not fall back), so `--host` takes no IPv6; others are closed without an answer.
- D10 Limits: 32 connections (8 per address), 4 uploads (then 503 + `Retry-After`), 30 s idle read, `max_mb` per request (413), 256 MiB kept free on the disk (507), ≤ 100 files per request. Wrong key: per IP, from the 5th failure 429, 1 s doubling to 5 min, table ≤ 1024 IPs; a right key resets it.
- D11 Files: stream to `.magic-drop-<random>.part` in the target dir (0600, `create_new`), complete only when the part's closing boundary arrived and the request ended well; fsync, publish with no-replace (`tempfile` `persist_noclobber`: `renameat2 NOREPLACE`, else `link` + `unlink`), then fsync the dir. A request is all or nothing: publish after the final boundary; on any error every part is removed. Left `.part` files go at every start.
- D12 Names: last component after `/` and `\`; drop control and bidi-override characters; trim dots/spaces at both ends (no dotfiles); ≤ 200 bytes on a char boundary keeping the extension; empty = `drop-<unix secs>`; taken = `name-2.ext`. `filename*=UTF-8''` wins over `filename`.
- D13 Answer: JSON `{"saved":["a.jpg"]}` / `{"error":"…"}`; no paths. Log to stderr: time-less line with peer IP, count, bytes; file names escaped; never the key. Notification "N files from iPhone" (names escaped for markup).
- D14 Unit `magic-drop.service`: `Restart=on-failure`, `NoNewPrivileges`, `ProtectSystem=strict`, `ProtectHome=read-only`, `ReadWritePaths=<drop dir> <state dir>`, `PrivateTmp`, `RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX`, `UMask=0077`.
- Rules: `unsafe_code` forbidden; no new crates beyond D5; Linux and macOS must compile.

## Review focus

1. Connection drops at 90 % of a video -> nothing visible in the folder, no `.part` left.
2. Two `IMG_0001.HEIC` in one request or in parallel -> both kept.
3. `\r\n--bound` fragments inside file bytes, or a boundary split over two reads -> bytes identical.
4. A silent client holding 32 connections -> freed after 10 s, uploads work again.
5. `../../.bashrc`, `C:\x\a.txt`, NUL, emoji, 5000-byte names -> safe name inside `dir`.

## Lanes

Contracts are in `src/cmd/drop.rs` and `src/cmd/drop/`. A lane edits only its files.

### Lane A: receiver (`drop/{http,multipart,store,throttle,server}.rs`, `tests/it/drop_server.rs`)

- [x] A1 `store.rs`: `clean_name(&str, now: u64) -> String` (D12); `Batch::new(dir)`, `Batch::file(&mut self, name) -> Result<&mut File>`, `Batch::publish(self) -> Result<Vec<String>>`, `Drop` removes parts (D11); `sweep(dir)`; `free_bytes(dir)`.
- [x] A2 `multipart.rs`: streaming parser over `impl Read`, memory ≤ 64 KiB, D11/D12 names; property-style test: every split position of a body gives the same bytes.
- [x] A3 `http.rs`: head parsing with `httparse`, body reader (length, chunked, limit), D8 rejections.
- [x] A4 `throttle.rs`: pure, clock passed in (D10); `peer_ok(IpAddr) -> bool` (D9).
- [x] A5 `server.rs`: `serve(listener, tls, ctx)`; threads, limits, deadlines, answers. Integration tests over real TLS with a test certificate: every Review focus line, wrong key reads no body, plain HTTP gets nothing, key rotation while running, 413/429/503/507.

### Lane B: setup (`drop/{tls,setup,unit}.rs`, `drop.rs`, `doctor.rs`, `main.rs`, docs, `tests/it/drop_setup.rs`)

- [x] B1 `tls.rs`: `create(paths, names)`, `server_config(paths)`, `fingerprint(der)` (upper hex with colons), `expires`; tests: chain verifies for the name with rustls-webpki through a rustls client, another name and an IP fail, no CA key in the state dir, modes.
- [x] B2 `setup.rs`: names (hostname + `.local`, validated `--host`), key create/rotate/hash, the printed guide (URL + QR through `qrencode -t ANSIUTF8` on stdin when present, never argv; fingerprint; exact Shortcut steps: Receive any input from Share Sheet -> Repeat with Each -> Get Contents of URL, POST, header `X-Drop-Key`, Request Body Form, field `file` = Repeat Item -> Show Notification with the answer, inside the loop: Shortcuts does not fail on 4xx). Setup restarts an enabled unit, also a failed one.
- [x] B3 `drop.rs` dispatch (D1), listener on `0.0.0.0` (D9); missing setup = exit 1 with the hint `magic drop setup`; `status` (names, port, dir, days to expiry, unit state).
- [x] B4 `unit.rs` + `install`/`uninstall` (D14; same overwrite and linger rules as `sync`); paths with spaces/`%` escaped.
- [x] B5 `magic doctor` section `drop`: certificate expiry (< 30 days = warn), avahi running (needed for `.local`), port open hint for firewalld/ufw, qrencode optional.
- [x] B6 Docs: `site/pages/docs.md`, README line, `docs/agents/project.md` entry (decisions + Unverified). Name LocalSend and Taildrop as alternatives.

### Integration (parent session)

Merge both lanes, remove the `dead_code` allowance, end-to-end `setup` -> `run` -> upload test, whole-branch security review, `pnpm run ci`, one PR.

**Known limit:** one LAN host with 4 addresses can hold all 32 connections (denial of service only).

**Unverified here (needs the owner's iPhone):** Shortcuts accepts the installed CA, its multipart form (length or chunked), large videos, `.local` lookup, where iOS shows the fingerprint, the sandbox options in a real user manager.
