// `magic tunnel` end to end: the real relay, a real app, real visitors. Run by
// `tests/it/tunnel.rs`, which makes the certificates: cargo test -p magic --test it tunnel_end
// TUNNEL_SLOW=1 adds 75 s of idling.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { once } from "node:events";
import http from "node:http";
import http2 from "node:http2";
import https from "node:https";
import { connect as tcp, createServer } from "node:net";
import tls from "node:tls";
import { gunzipSync, gzipSync } from "node:zlib";

const MAGIC = process.argv[2];
const TOKEN = randomBytes(32).toString("hex");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const { MAGIC_TUNNEL_KEY, MAGIC_TUNNEL_CERT, MAGIC_TUNNEL_RELAY_CERT, RELAY_KEY } = process.env;
const CA = `-----BEGIN CERTIFICATE-----\n${MAGIC_TUNNEL_CERT.replace(/(.{64})/g, "$1\n")}\n-----END CERTIFICATE-----\n`;
const sha = (b) => createHash("sha256").update(b).digest("hex");

async function until(what, f) {
  for (let i = 0; i < 200; i++) {
    if (await f()) return;
    await sleep(25);
  }
  assert.fail(`never happened: ${what}`);
}

// --- the app -------------------------------------------------------------------------------
const seen = { gone: 0, pulled: 0, sockets: [] };
const wsFrame = (op, payload) => {
  const n = payload.length;
  const head =
    n < 126
      ? Buffer.from([0x80 | op, n])
      : n < 65536
        ? Buffer.from([0x80 | op, 126, n >> 8, n & 255])
        : Buffer.concat([
            Buffer.from([0x80 | op, 127, 0, 0, 0, 0]),
            Buffer.from([n >>> 24, (n >> 16) & 255, (n >> 8) & 255, n & 255]),
          ]);
  return Buffer.concat([head, payload]);
};
/** Just enough of the server side of RFC 6455 (no fragments, as tungstenite sends none). */
function readFrames(socket, on) {
  let buf = Buffer.alloc(0);
  socket.on("data", (d) => {
    buf = Buffer.concat([buf, d]);
    for (;;) {
      if (buf.length < 2) return;
      let n = buf[1] & 127,
        at = 2;
      if (n === 126) {
        if (buf.length < 4) return;
        n = buf.readUInt16BE(2);
        at = 4;
      } else if (n === 127) {
        if (buf.length < 10) return;
        n = Number(buf.readBigUInt64BE(2));
        at = 10;
      }
      if (buf.length < at + 4 + n) return;
      const mask = buf.subarray(at, at + 4);
      const p = Buffer.from(buf.subarray(at + 4, at + 4 + n));
      for (let i = 0; i < n; i++) p[i] ^= mask[i & 3];
      const op = buf[0] & 15;
      buf = buf.subarray(at + 4 + n);
      on(op, p);
    }
  });
}
const big = randomBytes(5_000_000);
const app = http.createServer(async (req, res) => {
  const url = new URL(req.url, "http://x");
  if (url.pathname === "/echo") {
    const h = createHash("sha256");
    let n = 0;
    for await (const c of req) {
      h.update(c);
      n += c.length;
    }
    return res.end(
      JSON.stringify({
        method: req.method,
        url: req.url,
        headers: req.headers,
        n,
        sha: h.digest("hex"),
      }),
    );
  }
  if (url.pathname === "/big") return res.writeHead(200, { "content-length": big.length }).end(big);
  if (url.pathname === "/gzip") {
    return res
      .writeHead(200, { "content-type": "text/plain", "content-encoding": "gzip" })
      .end(gzipSync("squeezed"));
  }
  if (url.pathname === "/sse") {
    res.writeHead(200, { "content-type": "text/event-stream" });
    res.write("data: 1\n\n");
    const beat = setInterval(() => res.write(":\n\n"), 100);
    res.on("close", () => {
      seen.gone++;
      clearInterval(beat);
    });
    return;
  }
  if (url.pathname === "/endless") {
    const chunk = Buffer.alloc(65536);
    const more = () => {
      do seen.pulled += chunk.length;
      while (!res.destroyed && res.write(chunk));
    };
    res.on("drain", more);
    return more();
  }
  if (url.pathname === "/go") {
    return res
      .writeHead(302, {
        location: `http://localhost:${app.address().port}/there`,
        "set-cookie": ["a=1", "b=2; Domain=localhost"],
      })
      .end();
  }
  if (url.pathname === "/breaks") {
    res.writeHead(200, { "content-length": 100 }).write("half");
    return setTimeout(() => res.destroy(), 50);
  }
  if (url.pathname === "/none") return res.writeHead(204).end();
  res.writeHead(404, { "x-app": "yes" }).end("app says no");
});
app.on("upgrade", (req, socket) => {
  if (req.url === "/refuse")
    return socket.end("HTTP/1.1 403 Forbidden\r\ncontent-length: 2\r\n\r\nno");
  const accept = createHash("sha1")
    .update(req.headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")
    .digest("base64");
  const protocol = req.headers["sec-websocket-protocol"]?.split(",")[0];
  socket.write(
    `HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: upgrade\r\nsec-websocket-accept: ${accept}\r\n${protocol ? `sec-websocket-protocol: ${protocol}\r\n` : ""}\r\n`,
  );
  const s = { closed: null, socket, headers: req.headers };
  seen.sockets.push(s);
  socket.on("error", () => {});
  socket.write(wsFrame(1, Buffer.from("hello")));
  readFrames(socket, (op, p) => {
    if (op === 8) {
      s.closed = p.length ? p.readUInt16BE(0) : 1005;
      socket.end(wsFrame(8, p));
    } else if (p.toString() === "bye")
      socket.write(wsFrame(8, Buffer.from([0x0f, 0xa1, 0x6f, 0x6b])));
    else socket.write(wsFrame(op, p));
  });
});
await once(app.listen(0, "127.0.0.1"), "listening");
const PORT = app.address().port;

// --- the relay -----------------------------------------------------------------------------
const children = [];
/** The relay as at Fly.io; `direct` = without the line of the PROXY protocol. */
async function relay(direct) {
  const c = spawn(
    process.execPath,
    [new URL("../../src/cmd/tunnel/relay/relay.js", import.meta.url).pathname],
    {
      env: {
        PORT: direct ? "0" : String(await freePort()),
        TOKEN_SHA256: sha(TOKEN),
        RELAY_KEY,
        RELAY_CERT: MAGIC_TUNNEL_RELAY_CERT,
        ...(direct && { DIRECT: "1" }),
      },
      stdio: ["ignore", "pipe", "inherit"],
    },
  );
  children.push(c);
  if (!direct) {
    const port = lastPort;
    await until(
      "the relay listens",
      () =>
        new Promise((r) => {
          const s = tcp(port, "127.0.0.1", () => {
            s.destroy();
            r(true);
          });
          s.on("error", () => r(false));
        }),
    );
    return port;
  }
  const [line] = await once(c.stdout, "data");
  return Number(line);
}
let lastPort = 0;
async function freePort() {
  const s = createServer();
  await once(s.listen(0, "127.0.0.1"), "listening");
  lastPort = s.address().port;
  s.close();
  return lastPort;
}
/** Passes bytes on to `port`, can be shut, writes `first` before anything else and keeps a copy. */
async function door(port, { first, tap } = {}) {
  const open = new Set();
  const d = createServer((a) => {
    if (d.shut) return a.destroy();
    const b = tcp(port, "127.0.0.1");
    if (first) b.write(first);
    for (const [x, y] of [
      [a, b],
      [b, a],
    ]) {
      open.add(x);
      if (tap) x.on("data", (c) => tap.push(c));
      x.on("error", () => {});
      x.on("close", () => y.destroy());
      x.pipe(y);
    }
  });
  d.cut = () => {
    d.shut = true;
    for (const s of open) s.destroy();
  };
  await once(d.listen(0, "127.0.0.1"), "listening");
  d.port = d.address().port;
  return d;
}
const RELAY = await relay(true);

// --- visitors ------------------------------------------------------------------------------
/** A request to the relay under the public host name, with a check of the certificate. */
function visit(url, { method = "GET", headers = {}, body, agent = false } = {}) {
  const u = new URL(url);
  return new Promise((resolve, reject) => {
    const req = https.request(
      {
        host: "127.0.0.1",
        port: u.port,
        servername: u.hostname,
        ca: CA,
        method,
        path: u.pathname + u.search,
        headers: { host: u.host, ...headers },
        agent,
      },
      (res) => resolve({ req, res }),
    );
    req.on("error", reject);
    body?.pipe ? body.pipe(req) : req.end(body);
  });
}
async function read({ res }) {
  const parts = [];
  for await (const c of res) parts.push(c);
  return Buffer.concat(parts);
}
/** Nothing is shared there: no handshake, and the reason is a proper TLS alert. */
const dead = (url) =>
  get(url).then(
    () => false,
    (e) =>
      /unrecognized.name|ECONNRESET|socket hang up|disconnected/i.test(`${e.code} ${e.message}`),
  );
const get = async (url, o) => {
  const r = await visit(url, o);
  return { status: r.res.statusCode, headers: r.res.headers, body: await read(r) };
};

function ws(url, protocols) {
  const u = new URL(url);
  const key = randomBytes(16).toString("base64");
  const req = https.request({
    host: "127.0.0.1",
    port: u.port,
    servername: u.hostname,
    ca: CA,
    agent: false,
    path: u.pathname,
    headers: {
      host: u.host,
      connection: "upgrade",
      upgrade: "websocket",
      "sec-websocket-version": 13,
      "sec-websocket-key": key,
      ...(protocols && { "sec-websocket-protocol": protocols }),
    },
  });
  req.end();
  return new Promise((resolve, reject) => {
    req.on("error", reject);
    req.on("response", (res) =>
      read({ res }).then((body) => resolve({ refused: res.statusCode, body: body.toString() })),
    );
    req.on("upgrade", (res, socket, head) => {
      const got = [];
      const w = {
        res,
        got,
        socket,
        closed: null,
        send(op, p) {
          const f = wsFrame(op, p);
          const at = f.length - p.length;
          const mask = randomBytes(4);
          const masked = Buffer.from(p);
          for (let i = 0; i < p.length; i++) masked[i] ^= mask[i & 3];
          f[1] |= 0x80;
          socket.write(Buffer.concat([f.subarray(0, at), mask, masked]));
        },
        next: async () => {
          await until("a message", () => got.length);
          return got.shift();
        },
      };
      const on = (op, p) =>
        op === 8 ? (w.closed = p.length ? p.readUInt16BE(0) : 1005) : got.push([op, p]);
      socket.on("error", () => {});
      unmasked(socket, head, on);
      resolve(w);
    });
  });
}
function unmasked(socket, head, on) {
  let buf = Buffer.alloc(0);
  const eat = (d) => {
    buf = Buffer.concat([buf, d]);
    for (;;) {
      if (buf.length < 2) return;
      let n = buf[1] & 127,
        at = 2;
      if (n === 126) {
        if (buf.length < 4) return;
        n = buf.readUInt16BE(2);
        at = 4;
      } else if (n === 127) {
        if (buf.length < 10) return;
        n = Number(buf.readBigUInt64BE(2));
        at = 10;
      }
      if (buf.length < at + n) return;
      const op = buf[0] & 15,
        p = Buffer.from(buf.subarray(at, at + n));
      buf = buf.subarray(at + n);
      on(op, p);
    }
  };
  eat(head);
  socket.on("data", eat);
}

// --- magic ---------------------------------------------------------------------------------
function magic(args, { port = RELAY, token = TOKEN } = {}) {
  const c = spawn(MAGIC, ["tunnel", ...args], {
    env: { ...process.env, MAGIC_TUNNEL_RELAY: `127.0.0.1:${port}`, MAGIC_TUNNEL_TOKEN: token },
    stdio: "pipe",
  });
  children.push(c);
  c.out = "";
  c.err = "";
  c.stdout.on("data", (d) => (c.out += d));
  c.stderr.on("data", (d) => (c.err += d));
  c.ended = once(c, "close").then(([code]) => code);
  return c;
}
async function share(args, o) {
  const c = magic(["--json", ...args], o);
  await until(`an address (${args})`, () => c.out.endsWith("\n") || c.exitCode !== null);
  assert.equal(c.exitCode, null, c.err);
  c.url = JSON.parse(c.out).url;
  c.base = new URL(c.url).origin;
  return c;
}

const pem = (kind, b64) =>
  `-----BEGIN ${kind}-----\n${b64.replace(/(.{64})/g, "$1\n")}\n-----END ${kind}-----\n`;
const tests = [];
const test = (name, f) => tests.push([name, f]);

let t;
test("requests arrive as the app knows them", async () => {
  t = await share([`127.0.0.1:${PORT}`]);
  assert.match(t.base, /^https:\/\/[a-z2-9]{16}\.tunnel\.localhost:\d+$/);
  const host = new URL(t.base).host;
  const r = await get(`${t.base}/echo?a=1&b=%20x`, {
    headers: {
      origin: t.base,
      "x-forwarded-for": "127.0.0.1",
      "x-real-ip": "127.0.0.1",
      "x-own": "ä".normalize("NFC").codePointAt(0).toString(),
    },
  });
  assert.equal(r.status, 200);
  const e = JSON.parse(r.body);
  assert.equal(e.url, "/echo?a=1&b=%20x");
  assert.equal(e.headers.host, `localhost:${PORT}`);
  assert.equal(e.headers.origin, `http://localhost:${PORT}`);
  assert.equal(e.headers["x-forwarded-host"], host);
  assert.equal(e.headers["x-real-ip"], undefined);
  assert.equal(r.headers["x-robots-tag"], "noindex");
  const no = await get(`${t.base}/nothing`);
  assert.deepEqual(
    [no.status, no.headers["x-app"], no.body.toString()],
    [404, "yes", "app says no"],
  );
});
test("bodies arrive whole, in both directions", async () => {
  const up = await get(`${t.base}/echo`, {
    method: "POST",
    body: big,
    headers: { "content-length": big.length },
  });
  const e = JSON.parse(up.body);
  assert.deepEqual(
    [e.n, e.sha, e.headers["content-length"]],
    [big.length, sha(big), String(big.length)],
  );
  const down = await get(`${t.base}/big`);
  assert.deepEqual(
    [down.body.length, sha(down.body), down.headers["content-length"]],
    [big.length, sha(big), String(big.length)],
  );
  const zip = await get(`${t.base}/gzip`, { headers: { "accept-encoding": "gzip" } });
  const text = zip.headers["content-encoding"] === "gzip" ? gunzipSync(zip.body) : zip.body;
  assert.equal(text.toString(), "squeezed");
  const head = await get(`${t.base}/big`, { method: "HEAD" });
  assert.deepEqual([head.status, head.body.length], [200, 0]);
  assert.equal((await get(`${t.base}/none`)).status, 204);
});
test("redirects and cookies lead to the public address", async () => {
  const r = await get(`${t.base}/go`);
  assert.equal(r.headers.location, `${t.base}/there`);
  assert.deepEqual(r.headers["set-cookie"], ["a=1", "b=2"]);
});
test("a stream arrives while it is open, and ends at the app when the visitor leaves", async () => {
  const before = seen.gone;
  const r = await visit(`${t.base}/sse`);
  const [first] = await once(r.res, "data");
  assert.equal(first.toString(), "data: 1\n\n");
  r.req.destroy();
  await until("the app sees the visitor leave", () => seen.gone > before);
});
test("a slow visitor slows the app down and nobody else", async () => {
  const r = await visit(`${t.base}/endless`);
  r.res.pause();
  let last = -1;
  await until("the app has to wait", async () => {
    const same = seen.pulled === last;
    last = seen.pulled;
    await sleep(150);
    return same && last > 0;
  });
  assert.ok(seen.pulled < 40e6, `${seen.pulled} bytes read ahead`);
  assert.equal((await get(`${t.base}/echo`)).status, 200);
  r.req.destroy();
});
test("an answer that breaks off does not look complete", async () => {
  await assert.rejects(get(`${t.base}/breaks`));
});
test("sockets: text, bytes, protocol, close codes", async () => {
  const w = await ws(`${t.base}/ws`, "chat, other");
  assert.equal(w.res.headers["sec-websocket-protocol"], "chat");
  assert.deepEqual((await w.next())[1].toString(), "hello");
  w.send(1, Buffer.from("grüße"));
  assert.deepEqual(await w.next(), [1, Buffer.from("grüße")]);
  const blob = randomBytes(900_000);
  w.send(2, blob);
  const [op, back] = await w.next();
  assert.deepEqual([op, sha(back)], [2, sha(blob)]);
  w.send(8, Buffer.from([0x0f, 0xa2]));
  await until("the app sees the close code", () => seen.sockets.at(-1).closed === 4002);
  const x = await ws(`${t.base}/ws`);
  x.send(1, Buffer.from("bye"));
  await until("the visitor sees the close code", () => x.closed === 4001);
  const no = await ws(`${t.base}/refuse`);
  assert.deepEqual([no.refused, no.body], [403, "no"]);
});
test("nothing leads anywhere but to the one port", async () => {
  const raw = (head) =>
    new Promise((resolve) => {
      const s = tls.connect(
        { host: "127.0.0.1", port: RELAY, servername: new URL(t.base).hostname, ca: CA },
        () => s.write(head),
      );
      let got = "";
      s.on("data", (d) => (got += d));
      s.on("close", () => resolve(got));
      s.on("error", () => resolve(got));
      setTimeout(() => s.destroy(), 700);
    });
  const host = new URL(t.base).host;
  for (const line of [
    "GET //other.example/x",
    "GET /http://127.0.0.1:1/",
    "GET /../../x",
    "GET /\\other.example",
  ]) {
    const got = await raw(`${line} HTTP/1.1\r\nhost: ${host}\r\nconnection: close\r\n\r\n`);
    assert.match(got, /app says no|400|404/, line);
  }
  for (const bad of ["192.168.0.1:80", "example.com:80"]) {
    const c = magic([bad]);
    assert.equal(await c.ended, 2);
    assert.match(c.err, /only ports of this computer/);
  }
});
test("names without a tunnel and the relay itself tell nothing", async () => {
  for (const name of ["nobody.tunnel.localhost", "relay.tunnel.localhost", "localhost"]) {
    assert.ok(await dead(`https://${name}:${RELAY}/`), name);
  }
  const c = magic([String(PORT)], { token: "1".repeat(64) });
  assert.equal(await c.ended, 1);
  assert.match(c.err, /does not accept this token/);
  assert.equal(c.out, "");
});
test("another relay never gets the token", async () => {
  const got = [];
  const fake = tls.createServer({ key: pem("PRIVATE KEY", MAGIC_TUNNEL_KEY), cert: CA }, (s) =>
    s.on("data", (d) => got.push(d)).on("error", () => {}),
  );
  await once(fake.listen(0, "127.0.0.1"), "listening");
  const c = magic([String(PORT)], { port: fake.address().port });
  assert.equal(await c.ended, 1);
  assert.match(c.err, /not your relay/);
  assert.equal(got.length, 0);
  fake.close();
});
test("who sits in between, and the relay itself, see only sealed bytes", async () => {
  // One tap between visitor and relay, one between relay and computer.
  const outside = [],
    inside = [];
  const near = await door(RELAY, { tap: inside });
  const c = await share([String(PORT)], { port: near.port });
  const far = await door(RELAY, { tap: outside });
  const name = new URL(c.url).hostname;
  const secret = "s3cret-" + randomBytes(8).toString("hex");
  const r = await get(`https://${name}:${far.port}/echo?${secret}`, {
    method: "POST",
    headers: { host: new URL(c.url).host, cookie: secret },
    body: secret,
  });
  const e = JSON.parse(r.body);
  assert.ok(e.url.includes(secret) && e.headers.cookie === secret && e.n === secret.length);
  for (const [where, tap] of [
    ["visitor to relay", outside],
    ["relay to computer", inside],
  ]) {
    const all = Buffer.concat(tap);
    assert.ok(all.length > 1000, where);
    for (const text of [secret, "HTTP/1.1", "/echo", TOKEN])
      assert.ok(!all.includes(text), `${where}: ${text}`);
  }
  // The name is what remains visible on the way to the relay; on the way to the computer not even that.
  assert.ok(Buffer.concat(outside).includes(name));
  assert.ok(!Buffer.concat(inside).includes(name.split(".")[0]));
  c.kill();
  near.close();
  far.close();
});
test("the relay has no key that fits the certificate of the site", async () => {
  const seenCert = await new Promise((resolve, reject) => {
    const u = new URL(t.base);
    const s = tls.connect(
      { host: "127.0.0.1", port: RELAY, servername: u.hostname, ca: CA },
      () => {
        resolve(s.getPeerX509Certificate());
        s.destroy();
      },
    );
    s.on("error", reject);
  });
  const { createPrivateKey } = await import("node:crypto");
  assert.ok(seenCert.checkPrivateKey(createPrivateKey(pem("PRIVATE KEY", MAGIC_TUNNEL_KEY))));
  assert.ok(!seenCert.checkPrivateKey(createPrivateKey(pem("PRIVATE KEY", RELAY_KEY))));
});
test("HTTP/2, and a browser that reuses the connection for another tunnel", async () => {
  const u = new URL(t.base);
  const s = http2.connect(t.base, {
    createConnection: () =>
      tls.connect({
        host: "127.0.0.1",
        port: RELAY,
        servername: u.hostname,
        ca: CA,
        ALPNProtocols: ["h2"],
      }),
  });
  const ask = (headers, body) =>
    new Promise((resolve, reject) => {
      const q = s.request(headers);
      let status,
        text = "";
      q.on("response", (h) => (status = h[":status"]))
        .on("data", (d) => (text += d))
        .on("end", () => resolve({ status, text }))
        .on("error", reject);
      q.end(body);
    });
  const all = await Promise.all(
    Array.from({ length: 50 }, (_, i) =>
      ask({ ":path": `/echo?${i}`, ":method": "POST", cookie: ["a=1", "b=2"] }, "x".repeat(i)),
    ),
  );
  all.forEach((r, i) => {
    const e = JSON.parse(r.text);
    assert.deepEqual(
      [e.url, e.n, e.headers.cookie, e.headers.host],
      [`/echo?${i}`, i, "a=1; b=2", `localhost:${PORT}`],
    );
  });
  const other = await ask({ ":path": "/echo", ":authority": `other.tunnel.localhost:${RELAY}` });
  assert.equal(other.status, 421);
  s.close();
});
test("odd visitors: bytes one by one, no TLS, no name, half a greeting", async () => {
  const u = new URL(t.base);
  // The ClientHello in tiny pieces.
  const slow = createServer((a) => {
    const b = tcp(RELAY, "127.0.0.1");
    b.setNoDelay();
    let chain = Promise.resolve();
    a.on(
      "data",
      (d) =>
        (chain = chain.then(async () => {
          for (let i = 0; i < d.length; i += 97) {
            b.write(d.subarray(i, i + 97));
            await sleep(1);
          }
        })),
    );
    b.pipe(a);
    a.on("error", () => {}).on("close", () => b.destroy());
    b.on("error", () => {});
  });
  await once(slow.listen(0, "127.0.0.1"), "listening");
  const r = await get(`https://${u.hostname}:${slow.address().port}/echo`, {
    headers: { host: u.host },
  });
  assert.equal(r.status, 200);
  slow.close();
  const raw = (bytes) =>
    new Promise((resolve) => {
      const s = tcp(RELAY, "127.0.0.1", () => s.write(bytes));
      const got = [];
      s.on("data", (d) => got.push(d))
        .on("error", () => {})
        .on("close", () => resolve(Buffer.concat(got)));
    });
  assert.equal((await raw("GET / HTTP/1.1\r\nhost: x\r\n\r\n")).includes("HTTP"), false);
  await raw(Buffer.concat([Buffer.from([22, 3, 1, 0x40, 0]), randomBytes(16384)]));
  await raw(Buffer.from([22, 3, 1, 0xff, 0xff, 1]));
  await assert.rejects(
    new Promise((resolve, reject) =>
      tls
        .connect({ host: "127.0.0.1", port: RELAY, rejectUnauthorized: false }, resolve)
        .on("error", reject),
    ),
  );
  const half = tcp(RELAY, "127.0.0.1", () => half.write(Buffer.from([22, 3, 1])));
  half.on("error", () => {});
  assert.equal((await get(`${t.base}/echo`)).status, 200);
  half.destroy();
});
test("as at Fly.io: the visitor's address comes in the first line", async () => {
  const port = await relay(false);
  const own = await door(port, { first: "PROXY TCP4 198.51.100.7 192.0.2.1 50000 443\r\n" });
  const c = await share([String(PORT)], { port: own.port });
  const four = await door(port, { first: "PROXY TCP4 203.0.113.9 192.0.2.1 50000 443\r\n" });
  const six = await door(port, { first: "PROXY TCP6 2001:db8::9 2001:db8::1 50000 443\r\n" });
  const { hostname, host } = new URL(c.url);
  for (const [d, ip] of [
    [four, "203.0.113.9"],
    [six, "2001:db8::9"],
  ]) {
    const r = await get(`https://${hostname}:${d.port}/echo`, {
      headers: { host, "x-forwarded-for": "1.1.1.1" },
    });
    assert.equal(JSON.parse(r.body).headers["x-forwarded-for"], ip);
  }
  // Without the line nobody gets in.
  assert.ok(await dead(`https://${hostname}:${port}/echo`));
  c.kill();
  for (const d of [own, four, six]) d.close();
});
test("a fixed name: locked with a key, used once at a time", async () => {
  const c = await share([String(PORT), "--name", "shop"]);
  assert.match(c.url, /^https:\/\/shop\.tunnel\.localhost:\d+\/\?tunnel-key=[a-z2-9]{16}$/);
  const key = new URL(c.url).searchParams.get("tunnel-key");
  assert.equal((await get(`${c.base}/echo`)).status, 403);
  assert.equal((await ws(`${c.base}/ws`)).refused, 403);
  const welcome = await get(`${c.base}/echo?x=1&tunnel-key=${key}`);
  assert.deepEqual([welcome.status, welcome.headers.location], [302, "/echo?x=1"]);
  const cookie = welcome.headers["set-cookie"][0].split(";")[0];
  const inside = JSON.parse((await get(`${c.base}/echo`, { headers: { cookie } })).body);
  assert.equal(inside.headers.cookie, undefined);
  assert.equal((await get(`${c.base}/echo`, { headers: { "x-tunnel-key": key } })).status, 200);
  const second = magic([String(PORT), "--name", "shop"]);
  assert.equal(await second.ended, 1);
  assert.match(second.err, /in use/);
  assert.equal((await get(`${c.base}/echo`, { headers: { cookie } })).status, 200);
  c.kill("SIGTERM");
  assert.equal(await c.ended, 0);
  const again = await share([String(PORT), "--name", "shop", "--open"]);
  assert.equal((await get(`${again.base}/echo`)).status, 200);
  again.kill("SIGINT");
  assert.equal(await again.ended, 0);
});
test("the app can see the public host", async () => {
  const c = await share([String(PORT), "--keep-host", "--for", "3s"]);
  const e = JSON.parse((await get(`${c.base}/echo`, { headers: { origin: c.base } })).body);
  assert.deepEqual([e.headers.host, e.headers.origin], [new URL(c.base).host, c.base]);
  assert.equal(await c.ended, 0);
});
test("an app that is not there", async () => {
  const c = magic(["1"]);
  await until("an address", () => c.err.includes("Ctrl+C"));
  const r = await get(`${c.out.trim()}/x?secret=1`);
  assert.equal(r.status, 502);
  await until("the log line", () => c.err.includes("GET /x  502"));
  assert.ok(!c.err.includes("secret"));
  c.kill();
});
test("a lost connection comes back under the same address", async () => {
  const way = await door(RELAY);
  const c = await share([String(PORT)], { port: way.port });
  const host = `${new URL(c.url).hostname}:${way.port}`;
  const url = `https://${new URL(c.url).hostname}:${RELAY}/echo`;
  assert.equal((await get(url, { headers: { host } })).status, 200);
  way.cut();
  await until("the address is dead meanwhile", () => dead(url));
  way.shut = false;
  await until("it works again", () =>
    get(url, { headers: { host } }).then(
      (r) => r.status === 200,
      () => false,
    ),
  );
  c.kill();
  way.close();
});
test("the address is dead at once when stdin closes", async () => {
  const c = await share([String(PORT), "--while-stdin"]);
  const w = await ws(`${c.base}/ws`);
  assert.equal((await get(`${c.base}/echo`)).status, 200);
  c.stdin.end();
  assert.equal(await c.ended, 0);
  await until("dead", () => dead(`${c.base}/echo`));
  await until("its sockets too", () => w.closed !== null || w.socket.destroyed);
});
test("the address is dead after a crash as well", async () => {
  const c = await share([String(PORT)]);
  c.kill("SIGKILL");
  await c.ended;
  await until("dead", () => dead(`${c.base}/echo`));
});
test("many at once", async () => {
  const all = await Promise.all(Array.from({ length: 60 }, (_, i) => get(`${t.base}/echo?${i}`)));
  assert.deepEqual(
    all.map((r) => JSON.parse(r.body).url),
    all.map((_, i) => `/echo?${i}`),
  );
});

if (process.env.TUNNEL_SLOW) {
  test("an idle tunnel and its sockets stay open in their sleep", async () => {
    const w = await ws(`${t.base}/ws`);
    await w.next();
    await sleep(75_000);
    w.send(1, Buffer.from("awake"));
    assert.equal((await w.next())[1].toString(), "awake");
    assert.equal((await get(`${t.base}/echo`)).status, 200);
  });
}

let failed = 0;
for (const [name, f] of tests) {
  const began = Date.now();
  try {
    await Promise.race([
      f(),
      sleep(name.includes("sleep") ? 90_000 : 20_000).then(() => assert.fail("took too long")),
    ]);
    console.log(`ok    ${name} (${Date.now() - began} ms)`);
  } catch (e) {
    failed++;
    console.log(`FAIL  ${name}\n${e.stack}`);
  }
}
for (const c of children) c.kill("SIGKILL");
process.exit(failed ? 1 : 0);
