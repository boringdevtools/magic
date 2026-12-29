"use strict";

// Markdown of an answer to elements. Nothing in it ever becomes HTML: the text comes from the web.

function h(tag, props, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props ?? {})) {
    if (value === undefined || value === null || value === false) continue;
    if (key.startsWith("on")) el.addEventListener(key.slice(2), value);
    else if (key === "class") el.className = value;
    else if (key === "value") el.value = value;
    else el.setAttribute(key, value === true ? "" : value);
  }
  el.append(...children.flat(4).filter((c) => c !== undefined && c !== null && c !== false));
  return el;
}

const INLINE =
  /(`+)(.+?)\1|\*\*(.+?)\*\*|\*([^\s*](?:[^*]*[^\s*])?)\*|\[(\d+(?:\s*,\s*\d+)*)\](?!\()|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)|(https?:\/\/[^\s<>)\]]+[^\s<>)\].,;:!?])/g;

/** `cite(n)` and `link(url, children)` make what can be clicked. */
function inline(text, make) {
  const out = [];
  let from = 0;
  for (const m of text.matchAll(INLINE)) {
    // A number of a source stays on the line of its last word.
    const before = text.slice(from, m.index);
    if (before) out.push(m[5] === undefined ? before : before.replace(/ $/, "\u00a0"));
    from = m.index + m[0].length;
    if (m[2] !== undefined) out.push(h("code", null, m[2]));
    else if (m[3] !== undefined) out.push(h("strong", null, inline(m[3], make)));
    else if (m[4] !== undefined) out.push(h("em", null, inline(m[4], make)));
    else if (m[5] !== undefined) out.push(...m[5].split(",").map((n) => make.cite(Number(n))));
    else if (m[6] !== undefined) out.push(make.link(m[7], inline(m[6], make)));
    else out.push(make.link(m[8], m[8].replace(/^https?:\/\/(www\.)?/, "")));
  }
  if (from < text.length) out.push(text.slice(from));
  return out;
}

const ITEM = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/;

function listOf(lines, make) {
  const first = lines[0].match(ITEM);
  const items = [];
  for (const line of lines) {
    const m = line.match(ITEM);
    if (m && m[1].length <= first[1].length) items.push({ text: [m[3]], under: [] });
    else if (m || items.at(-1).under.length) items.at(-1).under.push(line);
    else items.at(-1).text.push(line.trim());
  }
  const number = /\d/.test(first[2]);
  return h(
    number ? "ol" : "ul",
    number && first[2] !== "1." ? { start: parseInt(first[2], 10) } : null,
    items.map((i) => h("li", null, inline(i.text.join(" "), make), i.under.length ? listOf(i.under, make) : null)),
  );
}

const cells = (line) =>
  line
    .trim()
    .replace(/^\||\|$/g, "")
    .split(/(?<!\\)\|/)
    .map((c) => c.trim().replaceAll("\\|", "|"));

function markdown(text, make) {
  const lines = text.split("\n");
  const out = [];
  let at = 0;
  const take = (test) => {
    const all = [];
    while (at < lines.length && test(lines[at], all.length)) all.push(lines[at++]);
    return all;
  };
  while (at < lines.length) {
    const line = lines[at];
    if (!line.trim()) at++;
    else if (/^\s*```/.test(line)) {
      at++;
      const code = take((l) => !/^\s*```/.test(l));
      at++;
      out.push(h("pre", null, h("code", null, code.join("\n"))));
    } else if (/^#{1,6}\s/.test(line)) {
      out.push(h("h3", null, inline(line.replace(/^#+\s+/, ""), make)));
      at++;
    } else if (line.includes("|") && /^\s*\|?\s*:?-{2,}/.test(lines[at + 1] ?? "")) {
      const rows = take((l) => l.includes("|"));
      out.push(
        h(
          "div",
          { class: "table" },
          h(
            "table",
            null,
            h("thead", null, h("tr", null, cells(rows[0]).map((c) => h("th", null, inline(c, make))))),
            h("tbody", null, rows.slice(2).map((r) => h("tr", null, cells(r).map((c) => h("td", null, inline(c, make)))))),
          ),
        ),
      );
    } else if (/^\s*>/.test(line)) {
      const quote = take((l) => /^\s*>/.test(l));
      out.push(h("blockquote", null, markdown(quote.map((l) => l.replace(/^\s*>\s?/, "")).join("\n"), make)));
    } else if (ITEM.test(line)) {
      out.push(listOf(take((l) => ITEM.test(l) || (/^\s+\S/.test(l) && l.trim())), make));
    } else {
      const para = take((l, n) => l.trim() && !(n && (ITEM.test(l) || /^\s*(```|>|#{1,6}\s)/.test(l))));
      out.push(h("p", null, inline(para.join(" "), make)));
    }
  }
  return out;
}

/** The text of a web page as magic keeps it: one line per paragraph, `##` before headings. */
function pageText(parts) {
  const out = [];
  let line = [];
  const end = () => {
    if (!line.length) return;
    const first = line[0];
    const heading = typeof first === "string" && first.match(/^#{1,6}\s+/);
    if (heading) line[0] = first.slice(heading[0].length).replace(/^§/, "");
    const item = typeof first === "string" && first.match(/^\s*- /);
    if (item) line[0] = first.slice(item[0].length);
    if (line.some((l) => typeof l !== "string" || l.trim())) out.push(h(heading ? "h3" : "p", item ? { class: "item" } : null, line));
    line = [];
  };
  for (const [text, marked] of parts) {
    text.split("\n").forEach((t, i) => {
      if (i) end();
      if (t) line.push(marked ? h("mark", null, t) : t);
    });
  }
  end();
  return out;
}
