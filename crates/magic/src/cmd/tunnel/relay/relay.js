// The relay of `magic tunnel`: one small machine at Fly.io in the owner's account. It reads the
// name in the first, unencrypted message of a TLS connection (SNI) and passes the bytes to the
// computer that shares this name. The keys are on that computer: the relay cannot read or
// change what goes through. It keeps and logs nothing. Frames are described in `../proto.rs`.
// Plain Node.js without packages; the computers talk to it in TLS with a pinned certificate.
"use strict";
const { createHash, timingSafeEqual } = require("node:crypto");
const net = require("node:net");
const tls = require("node:tls");

const VERSION = 1;
const WINDOW = 512 * 1024; // bytes in flight per stream and direction
const CHUNK = 16 * 1024;
const MAX_FRAME = 64 * 1024;
const MAX_STREAMS = 128; // per name
const MAX_ALL = 400;
const MAX_HELLO = 64 * 1024;
const HELLO_MS = 10_000;
const STALE_MS = 60_000; // computers send a ping every 20 s
const OPEN = 1, DATA = 2, END = 3, RESET = 4, CREDIT = 5, PING = 6, PONG = 7, HELLO = 8, REFUSED = 9;
/** What the computers say as SNI. */
const OWN = "relay.tunnel";

const TOKEN = Buffer.from(process.env.TOKEN_SHA256 ?? "", "hex");
const KEY = Buffer.from(process.env.RELAY_KEY ?? "", "base64");
const CERT = Buffer.from(process.env.RELAY_CERT ?? "", "base64");
// At Fly.io a line with the visitor's address comes first (PROXY protocol, version 1).
const DIRECT = process.env.DIRECT === "1";
if (TOKEN.length !== 32 || !KEY.length || !CERT.length) throw new Error("not configured");

/** name -> the computer that shares it */
const agents = new Map();
let waiting = 0;
let open = 0;

function frame(type, id, payload = Buffer.alloc(0)) {
  const head = Buffer.allocUnsafe(9);
  head[0] = type;
  head.writeUInt32BE(id, 1);
  head.writeUInt32BE(payload.length, 5);
  return Buffer.concat([head, payload]);
}
function credit(id, bytes) {
  const p = Buffer.allocUnsafe(4);
  p.writeUInt32BE(bytes);
  return frame(CREDIT, id, p);
}

/**
 * The server name in a ClientHello: a string, `null` for "more bytes needed", or `false` for
 * anything that is no TLS or has no name.
 */
function serverName(buf) {
  // The message may be spread over several records.
  const parts = [];
  let at = 0, have = 0, need = 4;
  while (have < need) {
    if (buf.length < at + 5) return buf.length && buf[0] !== 22 ? false : null;
    const size = buf.readUInt16BE(at + 3);
    if (buf[at] !== 22 || buf[at + 1] !== 3 || size === 0 || size > 16384) return false;
    const part = buf.subarray(at + 5, at + 5 + size);
    parts.push(part);
    have += part.length;
    if (need === 4 && have >= 4) {
      const head = Buffer.concat(parts);
      if (head[0] !== 1) return false;
      need = 4 + head.readUIntBE(1, 3);
      if (need > MAX_HELLO) return false;
    }
    if (part.length < size) { if (have < need) return null; break; }
    at += 5 + size;
  }
  const m = Buffer.concat(parts).subarray(4, need);
  try {
    let i = 34;
    i += 1 + m.readUInt8(i);
    i += 2 + m.readUInt16BE(i);
    i += 1 + m.readUInt8(i);
    const end = i + 2 + m.readUInt16BE(i);
    i += 2;
    while (i + 4 <= end) {
      const type = m.readUInt16BE(i), size = m.readUInt16BE(i + 2);
      if (type === 0) {
        if (m.readUInt8(i + 6) !== 0) return false;
        const name = m.subarray(i + 9, i + 9 + m.readUInt16BE(i + 7)).toString("latin1").toLowerCase();
        return /^[a-z0-9.-]{1,253}$/.test(name) ? name : false;
      }
      i += 4 + size;
    }
  } catch {}
  return false;
}

/** `PROXY TCP4 1.2.3.4 5.6.7.8 1234 443\r\n` -> [address, what follows], `null`, or `false`. */
function proxyLine(buf) {
  const end = buf.indexOf("\r\n");
  if (end < 0) return buf.length > 107 ? false : null;
  const m = /^PROXY (?:TCP[46] (\S+) \S+ \d+ \d+|UNKNOWN.*)$/.exec(buf.subarray(0, end).toString("latin1"));
  return end <= 107 && m ? [net.isIP(m[1] ?? "") ? m[1] : "", buf.subarray(end + 2)] : false;
}

// A fatal TLS alert "unrecognized_name": nothing is shared there.
const NO_NAME = Buffer.from([21, 3, 3, 0, 2, 2, 112]);

const server = net.createServer({ noDelay: true, allowHalfOpen: true }, (socket) => {
  socket.on("error", () => socket.destroy());
  if (waiting >= 200) return socket.destroy();
  waiting++;
  let buf = Buffer.alloc(0);
  let ip = DIRECT ? (socket.remoteAddress ?? "") : null;
  const late = setTimeout(() => socket.destroy(), HELLO_MS);
  const done = () => {
    if (buf === null) return;
    buf = null;
    waiting--;
    clearTimeout(late);
    socket.off("data", more);
  };
  const more = (d) => {
    buf = Buffer.concat([buf, d]);
    if (ip === null) {
      const line = proxyLine(buf);
      if (line === null) return;
      if (line === false) return socket.destroy();
      [ip, buf] = line;
    }
    const name = buf.length ? serverName(buf) : null;
    if (name === null) return void (buf.length > 2 * MAX_HELLO && socket.destroy());
    const first = buf;
    done();
    socket.pause();
    if (name === OWN) {
      socket.unshift(first);
      own.emit("connection", socket);
      return;
    }
    const agent = name && agents.get(name.split(".")[0]);
    if (!agent) return socket.end(NO_NAME, () => socket.destroy());
    visitor(agent, socket, ip, first);
  };
  socket.on("data", more);
  socket.on("end", () => buf !== null && socket.destroy());
  socket.on("close", done);
});

function visitor(agent, socket, ip, first) {
  if (agent.streams.size >= MAX_STREAMS || open >= MAX_ALL) return socket.destroy();
  do agent.next = (agent.next + 1) >>> 0;
  while (agent.streams.has(agent.next));
  const id = agent.next;
  const s = { socket, credit: WINDOW, held: 0, rest: [first], ended: false, sentEnd: false };
  agent.streams.set(id, s);
  open++;
  agent.send(frame(OPEN, id, Buffer.from(JSON.stringify({ ip }))));
  const pump = (s.pump = () => {
    while (s.rest.length && s.credit > 0 && !agent.full) {
      const part = s.rest[0].subarray(0, Math.min(CHUNK, s.credit));
      if (part.length === s.rest[0].length) s.rest.shift();
      else s.rest[0] = s.rest[0].subarray(part.length);
      s.credit -= part.length;
      agent.send(frame(DATA, id, part));
    }
    if (s.rest.length) return void socket.pause();
    if (s.ended && !s.sentEnd) { s.sentEnd = true; agent.send(frame(END, id)); }
    socket.resume();
  });
  socket.on("data", (d) => { s.rest.push(d); pump(); });
  socket.on("end", () => { s.ended = true; pump(); });
  socket.on("close", () => {
    if (!agent.streams.delete(id)) return;
    open--;
    // Both sides said END: the computer knows.
    if (!(s.sentEnd && s.gotEnd)) agent.send(frame(RESET, id));
  });
  pump();
}

// The owner's computers.
const own = tls.createServer(
  {
    key: pem("PRIVATE KEY", KEY),
    cert: pem("CERTIFICATE", CERT),
    minVersion: "TLSv1.3",
  },
  (socket) => {
    const late = setTimeout(() => socket.destroy(), HELLO_MS);
    let agent = null;
    let buf = Buffer.alloc(0);
    socket.on("error", () => socket.destroy());
    socket.on("end", () => socket.destroy());
    socket.on("close", () => { clearTimeout(late); if (agent) drop(agent); });
    socket.on("data", (d) => {
      buf = buf.length ? Buffer.concat([buf, d]) : d;
      let at = 0;
      while (!socket.destroyed && buf.length >= at + 9) {
        const size = buf.readUInt32BE(at + 5);
        if (size > MAX_FRAME) return socket.destroy();
        if (buf.length < at + 9 + size) break;
        const type = buf[at], id = buf.readUInt32BE(at + 1), payload = buf.subarray(at + 9, at + 9 + size);
        at += 9 + size;
        if (agent) { onFrame(agent, type, id, payload); continue; }
        if (type !== HELLO) return socket.destroy();
        clearTimeout(late);
        const answer = hello(socket, payload);
        if (typeof answer === "string") return socket.end(frame(REFUSED, 0, Buffer.from(answer)));
        agent = answer;
      }
      buf = buf.subarray(at);
    });
  },
);
own.on("tlsClientError", (_, socket) => socket.destroy());

function pem(kind, der) {
  return `-----BEGIN ${kind}-----\n${der.toString("base64").replace(/(.{64})/g, "$1\n")}\n-----END ${kind}-----\n`;
}

/** The computer's record, or why not. */
function hello(socket, payload) {
  let h;
  try { h = JSON.parse(payload); } catch { return "version"; }
  const token = createHash("sha256").update(String(h?.token ?? "")).digest();
  if (!timingSafeEqual(token, TOKEN)) return "token";
  if (h.version !== VERSION) return "version";
  if (h.name === undefined) {
    // `status`: only the question whether all this fits.
    socket.end(frame(HELLO, 0));
    return { streams: new Map(), name: null, socket, send() {} };
  }
  if (!/^[a-z0-9](?:[a-z0-9-]{0,54}[a-z0-9])?$/.test(h.name) || !/^[0-9a-f]{32}$/.test(h.run)) return "version";
  const old = agents.get(h.name);
  if (old) {
    if (old.run !== h.run && Date.now() - old.seen < STALE_MS) return "in use";
    drop(old);
    old.socket.destroy();
  }
  const agent = {
    name: h.name, run: h.run, socket, streams: new Map(), next: 0, seen: Date.now(), full: false,
    send(b) {
      if (socket.destroyed || socket.write(b) || this.full) return;
      // The line to the computer is slower than the visitors: they wait.
      this.full = true;
      socket.once("drain", () => {
        this.full = false;
        for (const s of [...this.streams.values()]) s.pump();
      });
    },
  };
  agents.set(h.name, agent);
  agent.send(frame(HELLO, 0));
  return agent;
}

function drop(agent) {
  if (agents.get(agent.name) === agent) agents.delete(agent.name);
  for (const s of agent.streams.values()) { open--; s.socket.destroy(); }
  agent.streams.clear();
}

function onFrame(agent, type, id, payload) {
  agent.seen = Date.now();
  if (type === PING) return agent.send(frame(PONG, 0));
  const s = agent.streams.get(id);
  if (!s) return;
  if (type === DATA && !s.gotEnd) {
    s.held += payload.length;
    if (s.held > WINDOW) return s.socket.destroy();
    s.socket.write(Buffer.from(payload), (e) => {
      if (e) return;
      s.held -= payload.length;
      if (agent.streams.get(id) === s) agent.send(credit(id, payload.length));
    });
  } else if (type === END && !s.gotEnd) {
    s.gotEnd = true;
    // The app is done; a visitor that does not close must not keep the place.
    s.socket.end(() => setTimeout(() => s.socket.destroy(), HELLO_MS).unref());
  } else if (type === RESET) {
    agent.streams.delete(id);
    open--;
    s.socket.destroy();
  } else if (type === CREDIT && payload.length === 4) {
    s.credit = Math.min(WINDOW, s.credit + payload.readUInt32BE());
    s.pump();
  }
}

setInterval(() => {
  for (const a of [...agents.values()]) if (Date.now() - a.seen > STALE_MS) a.socket.destroy();
}, 10_000).unref();

// Fly.io stops the machine when nobody is connected.
for (const s of ["SIGINT", "SIGTERM"]) process.on(s, () => process.exit(0));
server.listen(Number(process.env.PORT ?? 8443), DIRECT ? "127.0.0.1" : "0.0.0.0", () => {
  if (DIRECT) console.log(server.address().port);
});
