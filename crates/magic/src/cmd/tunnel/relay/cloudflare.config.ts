import { bindings, defineConfig, exports, triggers } from "cf/config";
import * as entrypoint from "./worker.js" with { type: "cf-worker" };

// `magic tunnel setup` puts the domain in.
const domain = "@DOMAIN@";

export default defineConfig({
  worker: {
    name: "magic-tunnel",
    entrypoint,
    compatibilityDate: "2026-12-01",
    compatibilityFlags: ["request_signal_passthrough"],
    workersDev: false,
    // Addresses of tunnels and paths must not end up in logs.
    observability: { enabled: false },
    env: {
      TOKEN_SHA256: bindings.secret(),
    },
    exports: { Tunnel: exports.durableObject({ storage: "sqlite" }) },
    triggers: [triggers.fetch({ pattern: `*-tunnel.${domain}/*`, zone: domain })],
  },
});
