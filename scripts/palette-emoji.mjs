#!/usr/bin/env node
// Generates crates/palette-base/data/emoji.tsv from the committed Unicode inputs (never fetched
// here): data/emoji-test-16.0.txt (emoji/16.0/emoji-test.txt) and data/cldr-46-annotations-en.xml.
// Row: char TAB name TAB keywords TAB group [TAB parent-char for a skin-tone child].
// `--check` fails when the committed output is stale.
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const data = join(dirname(fileURLToPath(import.meta.url)), "..", "crates", "palette-base", "data");
const out = join(data, "emoji.tsv");
const strip = (s) => s.replaceAll("️", "");
const decode = (s) =>
  s
    .replaceAll("&lt;", "<")
    .replaceAll("&gt;", ">")
    .replaceAll("&quot;", '"')
    .replaceAll("&apos;", "'")
    .replaceAll("&amp;", "&");

const keywords = new Map();
for (const m of readFileSync(join(data, "cldr-46-annotations-en.xml"), "utf8").matchAll(
  /<annotation cp="([^"]+)">([^<]*)<\/annotation>/g,
)) {
  keywords.set(
    decode(m[1]),
    decode(m[2])
      .split(" | ")
      .map((k) => k.trim())
      .filter(Boolean),
  );
}

const isTone = (c) => c >= 0x1f3fb && c <= 0x1f3ff;
const rows = [];
const base = new Map(); // char -> true
let group = "";
for (const line of readFileSync(join(data, "emoji-test-16.0.txt"), "utf8").split("\n")) {
  const g = line.match(/^# group: (.+)$/);
  if (g) group = g[1];
  const m = line.match(/^([0-9A-F ]+?)\s*; fully-qualified\s+# (\S+) E[\d.]+ (.+)$/);
  if (!m) continue;
  const cps = m[1].split(" ").map((h) => parseInt(h, 16));
  const ch = String.fromCodePoint(...cps);
  const tones = new Set(cps.filter(isTone));
  if (tones.size === 0) {
    if (group === "Component") continue;
    base.set(ch, true);
    const name = m[3];
    const kw = (keywords.get(strip(ch)) ?? [])
      .filter((k) => !name.split(/\W+/).includes(k))
      .slice(0, 8);
    rows.push([ch, name, kw.join(", "), group]);
  } else if (tones.size === 1 && cps.filter(isTone).length >= 1) {
    const parent = String.fromCodePoint(...cps.filter((c) => !isTone(c)));
    rows.push([ch, m[3], "", group, parent]);
  }
}
// Keep a tone row only when its parent exists as a plain emoji; the parent may need FE0F back.
const parents = new Set(rows.filter((r) => r.length === 4).map((r) => r[0]));
const tsv =
  rows
    .filter(
      (r) =>
        r.length === 4 ||
        parents.has(r[4]) ||
        parents.has(r[4] + "️") ||
        [...parents].some((p) => strip(p) === r[4]),
    )
    .map((r) => {
      if (r.length === 5) {
        const p = [...parents].find((p) => strip(p) === r[4]) ?? r[4];
        r[4] = p;
      }
      return r.join("\t");
    })
    .join("\n") + "\n";

if (process.argv.includes("--check")) {
  if (readFileSync(out, "utf8") !== tsv) {
    console.error("emoji.tsv is stale: run node scripts/palette-emoji.mjs");
    process.exit(1);
  }
} else {
  writeFileSync(out, tsv);
  console.log(`${rows.length} rows, ${tsv.length} bytes`);
}
