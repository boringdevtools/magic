// Stand-ins for `magic tunnel setup`, started by `tests/it/tunnel.rs`.
//   fakes.mjs fly <dir>        an API like that of Fly.io; runs the relay it is given
//   fakes.mjs cf <dir> <args>  Cloudflare's CLI, as far as setup uses it; records in dns.json
import { spawn } from "node:child_process";
import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import { createServer } from "node:net";

const [, , what, dir, ...args] = process.argv;

if (what === "cf") {
  const file = `${dir}/dns.json`;
  const all = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : [];
  const opt = (name) => args[args.indexOf(name) + 1];
  const say = (v) => console.log(JSON.stringify(v));
  const txt = (path, body) =>
    process.env.CHALLTESTSRV &&
    fetch(`${process.env.CHALLTESTSRV}/${path}`, { method: "POST", body: JSON.stringify(body) });
  const [a, b, c] = args;
  if (`${a} ${b}` === "auth whoami") say({ authenticated: true });
  else if (`${a} ${b} ${c}` === "dns records list")
    say(all.filter((r) => r.name === opt("--name")));
  else if (`${a} ${b} ${c}` === "dns records create") {
    const r = {
      id: String(Date.now()) + Math.random().toString(36).slice(2),
      ...JSON.parse(opt("--body")),
    };
    writeFileSync(file, JSON.stringify([...all, r]));
    if (r.type === "TXT")
      await txt("set-txt", { host: `${r.name}.`, value: r.content.replaceAll('"', "") });
    say(r);
  } else if (`${a} ${b} ${c}` === "dns records delete") {
    const gone = all.find((r) => r.id === args[3]);
    if (!gone || !args.includes("--force")) process.exit(1);
    writeFileSync(file, JSON.stringify(all.filter((r) => r !== gone)));
    if (gone.type === "TXT") await txt("clear-txt", { host: `${gone.name}.` });
    say({});
  } else process.exit(1);
}

if (what === "fly") {
  // The address of the relay to come is known from the start, like the real one.
  const s = createServer();
  await new Promise((r) => s.listen(0, "127.0.0.1", r));
  const port = s.address().port;
  await new Promise((r) => s.close(r));
  let app = null,
    secrets = {},
    ips = [],
    machine = null,
    relay = null;
  const start = async () => {
    relay?.kill();
    const f = machine.config.files[0];
    writeFileSync(`${dir}/relay.js`, Buffer.from(f.raw_value, "base64"));
    // Without the PROXY protocol, which only Fly.io adds.
    relay = spawn(process.execPath, [`${dir}/relay.js`], {
      env: { ...machine.config.env, ...secrets, PORT: String(port), DIRECT: "1" },
      stdio: ["ignore", "pipe", "inherit"],
    });
    await new Promise((r) => relay.stdout.once("data", r));
  };
  const server = http.createServer(async (req, res) => {
    let text = "";
    for await (const c of req) text += c;
    appendFileSync(`${dir}/fly.log`, `${req.method} ${req.url} ${text}\n`);
    const say = (status, v) =>
      res.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(v));
    if (req.headers.authorization !== "Bearer fm2_test_token_of_fly")
      return say(401, { error: "no" });
    const body = text ? JSON.parse(text) : null;
    const path = new URL(req.url, "http://x").pathname.replace("/v1/apps", "");
    const at = path.split("/").slice(2).join("/");
    if (req.method === "POST" && path === "") {
      app = body.name;
      return say(201, { id: app });
    }
    if (!app || path.split("/")[1] !== app) return say(404, { error: "not found" });
    switch (`${req.method} ${at.split("/")[0]}`) {
      case "GET ":
        return say(200, { name: app });
      case "DELETE ":
        app = null;
        relay?.kill();
        return say(202, {});
      case "POST secrets":
        Object.assign(secrets, body.values);
        return say(200, { version: 1 });
      case "GET ip_assignments":
        return say(200, { ips });
      case "POST ip_assignments": {
        const ip = { ip: body.type === "v4" ? "192.0.2.77" : "2001:db8::77", shared: false };
        ips.push(ip);
        return say(200, ip);
      }
      case "GET machines":
        return say(200, at.endsWith("/wait") ? { ok: true } : machine ? [machine] : []);
      case "POST machines":
        machine = { id: "m1", config: body.config };
        await start();
        return say(200, machine);
      default:
        return say(500, { error: "unexpected" });
    }
  });
  server.listen(0, "127.0.0.1", () =>
    console.log(`http://127.0.0.1:${server.address().port} 127.0.0.1:${port}`),
  );
  process.on("exit", () => relay?.kill());
  process.stdin.on("end", () => process.exit(0)).resume();
}
