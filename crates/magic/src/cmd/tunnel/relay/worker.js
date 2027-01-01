// The relay of `magic tunnel`: a Worker in the owner's Cloudflare account. One Durable Object
// per name holds one WebSocket to the owner's computer (the agent) and passes requests of
// visitors through it. Frames are described in `../proto.rs`. It keeps and logs nothing.
import { DurableObject } from "cloudflare:workers";

const VERSION = 1;
const WINDOW = 1 << 20; // bytes in flight per stream and direction
const CHUNK = 1 << 16;
const MAX_MESSAGE = 1 << 20;
const MAX_STREAMS = 100;
// The agent sends "ping" every 20 s; one that was silent for longer is gone.
const STALE_MS = 60_000;

const OPEN = 1, HEAD = 1, DATA = 2, END = 3, RESET = 4, CREDIT = 5, TEXT = 6, BINARY = 7, CLOSE = 8;

const encoder = new TextEncoder();
const decoder = new TextDecoder();

const text = (status, body) =>
  new Response(body + "\n", {
    status,
    headers: {
      "content-type": "text/plain; charset=utf-8",
      "cache-control": "no-store",
      "x-robots-tag": "noindex",
    },
  });
const closed = () => text(404, "Nothing is shared at this address.");

/** `abc` for `abc-tunnel.example.com`, else null. */
export const nameOf = (host) => /^([a-z0-9](?:[a-z0-9-]{0,54}[a-z0-9])?)-tunnel\./.exec(host)?.[1] ?? null;

function frame(type, id, payload = new Uint8Array(0)) {
  const out = new Uint8Array(5 + payload.byteLength);
  out[0] = type;
  new DataView(out.buffer).setUint32(1, id);
  out.set(payload, 5);
  return out;
}

function credit(id, bytes) {
  const p = new Uint8Array(4);
  new DataView(p.buffer).setUint32(0, bytes);
  return frame(CREDIT, id, p);
}

async function allowed(request, env) {
  const token = /^Bearer (\S{20,200})$/.exec(request.headers.get("authorization") ?? "")?.[1];
  const want = Uint8Array.from((env.TOKEN_SHA256 ?? "").match(/[0-9a-f]{2}/g) ?? [], (h) => parseInt(h, 16));
  if (!token || want.byteLength !== 32) return false;
  const got = await crypto.subtle.digest("SHA-256", encoder.encode(token));
  return crypto.subtle.timingSafeEqual(got, want);
}

export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);
    const name = nameOf(url.hostname);
    if (!name) return closed();
    if (url.protocol === "http:" && !url.hostname.endsWith(".localhost")) {
      url.protocol = "https:";
      return Response.redirect(url.href, 308);
    }
    if (name !== "relay") return ctx.exports.Tunnel.getByName(name).fetch(request);

    // The owner's side. Without the token it looks like any unused name.
    if (!(await allowed(request, env))) {
      return request.headers.has("authorization") ? text(401, "wrong token") : closed();
    }
    if (url.pathname === "/status") return Response.json({ version: VERSION });
    const wanted = nameOf(`${url.searchParams.get("name")}-tunnel.`);
    const run = url.searchParams.get("run") ?? "";
    if (url.pathname !== "/connect" || !wanted || wanted === "relay" || !/^[0-9a-f]{32}$/.test(run)) {
      return text(400, "bad request");
    }
    if (request.headers.get("upgrade") !== "websocket") return text(426, "WebSocket expected");
    // Only this branch reaches an object with a `relay-tunnel` host.
    return ctx.exports.Tunnel.getByName(wanted).fetch(request);
  },
};

export class Tunnel extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    /** Open HTTP requests. Sockets of visitors live in `ctx` and survive hibernation. */
    this.streams = new Map();
    // Random start: an id from before a hibernation is not used again.
    this.next = crypto.getRandomValues(new Uint32Array(1))[0];
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  fetch(request) {
    const url = new URL(request.url);
    return nameOf(url.hostname) === "relay" ? this.connect(url) : this.visit(request, url);
  }

  agent() {
    return this.ctx.getWebSockets("agent").find((ws) => ws.readyState === 1 && !ws.deserializeAttachment().gone);
  }

  connect(url) {
    const run = url.searchParams.get("run");
    const old = this.agent();
    if (old) {
      const was = old.deserializeAttachment();
      const seen = this.ctx.getWebSocketAutoResponseTimestamp(old)?.getTime() ?? was.at;
      if (was.run !== run && Date.now() - seen < STALE_MS) return text(409, "name in use");
      this.drop(old);
      old.close(4000, "replaced");
    }
    const [client, server] = Object.values(new WebSocketPair());
    this.ctx.acceptWebSocket(server, ["agent"]);
    server.serializeAttachment({ agent: true, run, at: Date.now() });
    return new Response(null, { status: 101, webSocket: client });
  }

  /** The agent `ws` is gone: everything that went through it ends. */
  drop(ws) {
    const info = ws.deserializeAttachment();
    if (info.gone) return;
    ws.serializeAttachment({ ...info, gone: true });
    for (const id of [...this.streams.keys()]) this.fail(id);
    for (const visitor of this.ctx.getWebSockets("visitor")) {
      shut(visitor, 1012, "");
    }
  }

  send(data) {
    try {
      this.agent()?.send(data);
    } catch {}
  }

  async visit(request, url) {
    if (!this.agent()) return closed();
    if (this.streams.size + this.ctx.getWebSockets("visitor").length >= MAX_STREAMS) {
      return text(503, "Too many requests at once.");
    }
    do this.next = (this.next + 1) >>> 0;
    while (this.streams.has(this.next) || this.ctx.getWebSockets(`v${this.next}`).length);
    const id = this.next;
    const ws = request.headers.get("upgrade")?.toLowerCase() === "websocket";
    const s = { ws, method: request.method, credit: WINDOW, held: 0 };
    this.streams.set(id, s);
    const answer = new Promise((resolve) => (s.answer = resolve));
    const open = {
      method: request.method,
      path: url.pathname + url.search,
      ip: request.headers.get("cf-connecting-ip") ?? "",
      headers: [...request.headers],
      ws,
      body: !ws && request.body !== null,
    };
    this.send(frame(OPEN, id, encoder.encode(JSON.stringify(open))));
    request.signal?.addEventListener("abort", () => {
      if (this.streams.has(id)) this.reset(id);
    });
    if (open.body) this.ctx.waitUntil(this.upload(id, s, request.body));
    return answer;
  }

  async upload(id, s, body) {
    const reader = body.getReader();
    s.cancel = () => reader.cancel().catch(() => {});
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        for (let at = 0; at < value.byteLength; at += CHUNK) {
          const part = value.subarray(at, at + CHUNK);
          while (s.credit < part.byteLength && !s.over) await new Promise((r) => (s.wake = r));
          if (s.over) return;
          s.credit -= part.byteLength;
          this.send(frame(DATA, id, part));
        }
      }
      if (!s.over) this.send(frame(END, id));
    } catch {
      if (!s.over) this.reset(id);
    }
  }

  /** Forget a stream; its visitor gets what is left of an answer, or an error. */
  end(id) {
    const s = this.streams.get(id);
    if (!s) return;
    this.streams.delete(id);
    s.over = true;
    s.wake?.();
    s.cancel?.();
    return s;
  }

  fail(id) {
    const s = this.end(id);
    if (!s) return;
    s.answer(text(502, "The connection to the computer that shares this was lost."));
    s.writer?.abort(new Error("lost")).catch(() => {});
  }

  reset(id) {
    this.send(frame(RESET, id));
    this.fail(id);
  }

  webSocketMessage(ws, message) {
    const info = ws.deserializeAttachment();
    if (info.gone) return;
    if (!info.agent) {
      const binary = typeof message !== "string";
      const payload = binary ? new Uint8Array(message) : encoder.encode(message);
      if (payload.byteLength > MAX_MESSAGE) {
        this.send(closing(info.id, 1009, ""));
        shut(ws, 1009, "");
      } else {
        this.send(frame(binary ? BINARY : TEXT, info.id, payload));
      }
      return;
    }
    if (typeof message === "string" || message.byteLength < 5) return;
    const type = new Uint8Array(message, 0, 1)[0];
    const id = new DataView(message).getUint32(1);
    const payload = new Uint8Array(message, 5);
    if (type === TEXT || type === BINARY || type === CLOSE) {
      const visitor = this.ctx.getWebSockets(`v${id}`)[0];
      if (!visitor) return;
      if (type === CLOSE) {
        const { code, reason } = JSON.parse(decoder.decode(payload));
        shut(visitor, code, reason);
      } else {
        try {
          visitor.send(type === TEXT ? decoder.decode(payload) : payload);
        } catch {}
      }
      return;
    }
    const s = this.streams.get(id);
    if (s) this.answer(id, s, type, payload);
  }

  answer(id, s, type, payload) {
    if (type === HEAD && !s.head) {
      s.head = true;
      const { status, headers: list } = JSON.parse(decoder.decode(payload));
      const headers = new Headers();
      for (const [k, v] of list) {
        try {
          headers.append(k, v);
        } catch {}
      }
      headers.set("x-robots-tag", "noindex");
      if (status === 101) {
        const [client, server] = Object.values(new WebSocketPair());
        this.ctx.acceptWebSocket(server, ["visitor", `v${id}`]);
        server.serializeAttachment({ id });
        this.end(id);
        s.answer(new Response(null, { status, headers, webSocket: client }));
        return;
      }
      let body = null;
      if (s.method !== "HEAD" && ![204, 205, 304].includes(status)) {
        const length = headers.get("content-length");
        const known = length !== null && /^\d{1,15}$/.test(length);
        const pipe = known ? new FixedLengthStream(Number(length)) : new IdentityTransformStream();
        s.writer = pipe.writable.getWriter();
        // The visitor left.
        s.writer.closed.catch(() => this.streams.has(id) && this.reset(id));
        body = pipe.readable;
      }
      // "manual": a compressed body passes as it is.
      const encodeBody = headers.has("content-encoding") ? "manual" : "automatic";
      s.answer(new Response(body, { status, headers, encodeBody }));
    } else if (type === DATA && s.writer) {
      s.held += payload.byteLength;
      if (s.held > WINDOW + CHUNK) return this.reset(id);
      // Resolves when the visitor took it: that is what the agent may send again.
      s.writer.write(payload).then(
        () => {
          s.held -= payload.byteLength;
          if (this.streams.has(id)) this.send(credit(id, payload.byteLength));
        },
        () => this.streams.has(id) && this.reset(id),
      );
    } else if (type === END && s.head) {
      // The stream stays until the visitor has everything, so that a lost one is noticed.
      const done = () => this.end(id);
      s.writer ? s.writer.close().then(done, done) : done();
    } else if (type === RESET) {
      this.fail(id);
    } else if (type === CREDIT && payload.byteLength === 4) {
      s.credit += new DataView(payload.buffer, payload.byteOffset).getUint32(0);
      s.wake?.();
    }
  }

  webSocketClose(ws, code, reason) {
    const info = ws.deserializeAttachment();
    if (info.agent) this.drop(ws);
    else if (!info.gone) this.send(closing(info.id, code, reason));
    shut(ws, code, reason);
  }

  webSocketError(ws) {
    this.webSocketClose(ws, 1011, "");
  }
}

const closing = (id, code, reason) => frame(CLOSE, id, encoder.encode(JSON.stringify({ code, reason })));

/** Close a visitor's socket once; 1005, 1006 and 1015 must not be sent. */
function shut(ws, code, reason) {
  const info = ws.deserializeAttachment();
  if (!info.agent) ws.serializeAttachment({ ...info, gone: true });
  try {
    const ok = code === 1000 || (code >= 1001 && code <= 1014 && ![1004, 1005, 1006].includes(code)) || (code >= 3000 && code <= 4999);
    ok ? ws.close(code, reason) : ws.close();
  } catch {}
}
