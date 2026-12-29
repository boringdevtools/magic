"use strict";

const $ = (id) => document.getElementById(id);

// ---- the server

let key = "";
let version = "";
/** The search that is shown; `null` = none. */
let now = null;

class Failed extends Error {}

async function ask(path, body) {
  let answer;
  try {
    answer = await fetch(path, {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Magic-Key": key },
      body: JSON.stringify(body ?? {}),
    });
  } catch {
    throw new Failed("");
  }
  const json = await answer.json();
  if (!answer.ok) throw new Failed(json.error);
  return json;
}

/** Runs something that the user asked for; says what went wrong. */
async function act(path, body, done) {
  try {
    const answer = await ask(path, body);
    if (done) toast(done);
    return answer;
  } catch (e) {
    toast(e.message || "No answer from magic.", true);
    return null;
  }
}

async function follow() {
  let failed = 0;
  for (;;) {
    try {
      const news = await ask("/api/news", { seen: version });
      failed = 0;
      if (news.version === version) continue;
      const other = news.search?.name !== now?.name;
      version = news.version;
      now = news.search;
      if (other) {
        closeReader();
        chosen = false;
        $("main").scrollTop = 0;
      }
      render();
      if (other || Date.now() - listed > 3000) loadList();
    } catch {
      if (++failed > 5) return stopped();
      await new Promise((r) => setTimeout(r, 400));
    }
  }
}

function stopped() {
  document.body.append(
    h("div", { class: "over" }, h("h2", null, "This page is closed"), h("p", null, h("code", null, "magic search open"), " brings it back.")),
  );
}

let toastTimer;
function toast(text, bad) {
  const el = $("toast");
  el.className = bad ? "bad" : "";
  el.textContent = text;
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (el.hidden = true), bad ? 7000 : 2500);
}

// ---- one search

/** Address of the row that the keys act on. */
let selected = "";
/** The user went there; before that it is always the first one. */
let chosen = false;

const host = (s) => s.host;
const same = (url) => ({ name: now.name, url });
const rows = () => (now ? [...now.sources, ...now.found] : []);
const row = () => rows().find((r) => r.url === selected);

const make = {
  cite(n) {
    const source = now.sources.find((s) => s.n === n);
    const chip = h("button", { type: "button", class: `cite${source ? "" : " lost"}`, tabindex: "-1", "aria-label": `Source ${n}` }, String(n));
    if (!source) return chip;
    chip.addEventListener("click", () => {
      hideCard();
      select(source.url, true);
      read();
    });
    chip.addEventListener("mouseenter", () => showCard(chip, source));
    chip.addEventListener("mouseleave", hideCard);
    return chip;
  },
  link(url, children) {
    // Only pages of the list are opened by magic, in the right browser profile.
    const known = rows().some((r) => r.url === url);
    const props = { href: url, target: "_blank", rel: "noreferrer noopener", tabindex: "-1" };
    if (known) props.onclick = (e) => (e.preventDefault(), act("/api/open", same(url)));
    return h("a", props, children);
  },
};

function showCard(chip, s) {
  const card = $("card");
  card.replaceChildren(
    h("b", null, s.title || s.host),
    h("span", { class: "host" }, `${s.host}${mark(s)}`),
    s.quote ? h("q", null, s.quote) : null,
  );
  card.hidden = false;
  const at = chip.getBoundingClientRect();
  const size = card.getBoundingClientRect();
  const left = Math.max(12, Math.min(at.left - 20, innerWidth - size.width - 12));
  const below = at.bottom + 8 + size.height < innerHeight;
  card.style.left = `${left}px`;
  card.style.top = `${below ? at.bottom + 8 : at.top - size.height - 8}px`;
}
const hideCard = () => ($("card").hidden = true);

const mark = (s) => (s.proven ? " · quote found on the page" : s.quote ? " · quote not found on the page" : "");

function progress(s) {
  if (s.problem) return ["bad", s.problem];
  if (s.stage === "searching") return ["busy", "Searching"];
  if (s.stage === "reading") return ["busy", `Reading the best pages · ${s.read} read`];
  if (!s.answer) {
    if (!s.runs.length) return ["", "Not searched yet"];
    return s.claude ? ["busy", "Claude reads the pages and writes the answer"] : ["", "No answer yet"];
  }
  const quotes = s.sources.filter((x) => x.quote);
  const proven = quotes.filter((x) => x.proven).length;
  if (quotes.length && proven === quotes.length) return ["good", `${proven} of ${quotes.length} quotes found on their pages`];
  if (quotes.length) return ["bad", `${proven} of ${quotes.length} quotes found on their pages`];
  return ["", "No quotes"];
}

const day = (date) => {
  const d = new Date(`${date}T12:00`);
  return Number.isNaN(d.getTime()) ? date : d.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
};

function engines(s) {
  return h(
    "ul",
    { class: "engines", "aria-label": "Search engines" },
    s.runs.map((r) => {
      const state = r.problem ? "failed" : r.count === null ? "busy" : "";
      const says = r.problem ? "failed" : r.count === null ? "…" : String(r.count);
      return h("li", { class: state, title: r.problem ?? (r.count === null ? "is asked" : `${r.count} results in ${(r.ms / 1000).toFixed(1)} s`) }, r.engine, h("b", null, says));
    }),
  );
}

const by = (names) => names.split(",").map((n) => n.trim()).filter(Boolean).join(" · ");

function sourceRow(s) {
  return h(
    "article",
    { class: "source", "data-url": s.url, tabindex: "-1", onclick: () => (select(s.url), read()) },
    h("span", { class: "n" }, String(s.n)),
    h(
      "div",
      null,
      h("div", { class: "title" }, h("span", { class: "name" }, s.title || s.url), s.kept ? h("span", { class: "star", title: "kept by you" }, "★") : null),
      h("div", { class: "meta" }, h("span", { class: "host" }, s.host), by(s.by)),
      s.quote ? h("blockquote", { class: s.proven ? "proven" : "open", title: mark(s).slice(3) }, s.quote) : null,
    ),
  );
}

function foundRow(f) {
  return h(
    "article",
    { class: "found", "data-url": f.url, tabindex: "-1", onclick: () => (select(f.url), read()) },
    h("div", { class: "title" }, h("span", { class: "name" }, f.title || f.url), h("span", { class: "meta" }, h("span", { class: "host" }, f.host), by(f.by))),
    f.text ? h("p", null, f.text) : null,
  );
}

function render() {
  const s = now;
  document.title = `${s ? s.question : "Search"} · magic search`;
  hideCard();
  document.body.classList.toggle("empty", !s);
  if (!s) {
    $("search").replaceChildren(
      h("div", { class: "start" }, h("img", { src: "/icon.svg", alt: "", width: "56", height: "56" }), h("h2", null, "What do you want to know?"), h("p", null, "Several search engines, one answer with checked sources. Every search stays in the list.")),
    );
    if ($("form").hidden) type("new");
    return keys();
  }
  const [tone, text] = progress(s);
  const answer = s.answer
    ? h("section", { class: "answer" }, markdown(s.answer, make))
    : tone === "busy"
      ? h("section", { class: "answer waiting", "aria-hidden": "true" }, h("i"), h("i"), h("i"), h("i"))
      : h("section", { class: "answer none" }, h("p", null, "No answer yet. ", h("kbd", null, "a"), " lets Claude write it from the pages below."));
  if (!chosen || !row()) selected = rows()[0]?.url ?? "";
  $("search").replaceChildren(
    ...[
      h(
        "header",
        null,
        h("h2", null, s.question),
        h("div", { class: "facts" }, h("span", { class: `state ${tone}`, role: "status" }, text), h("span", null, day(s.date)), s.account ? h("span", { title: "Claude account of this search" }, `Claude: ${s.account}`) : null, s.tags.map((t) => h("span", { class: "tag" }, t))),
        s.runs.length ? engines(s) : null,
      ),
      answer,
      s.unsure ? h("section", { class: "unsure" }, h("h3", null, "Unsure"), markdown(s.unsure, make)) : null,
      s.sources.length ? h("section", { class: "sources" }, h("h3", null, "Sources"), s.sources.map(sourceRow)) : null,
      s.found.length ? h("section", { class: "others" }, h("h3", null, s.sources.length ? "Also found" : "Found", h("small", null, String(s.found.length))), s.found.map(foundRow)) : null,
      s.searches.length ? h("section", { class: "past" }, h("h3", null, "Searched for"), h("ul", null, s.searches.map((x) => h("li", null, inline(x, make))))) : null,
    ].filter(Boolean),
  );
  showSelected();
  keys();
}

function showSelected(scroll) {
  for (const el of document.querySelectorAll("#search [data-url]")) {
    const on = el.dataset.url === selected;
    el.classList.toggle("on", on);
    if (on) el.setAttribute("aria-current", "true");
    else el.removeAttribute("aria-current");
    if (on && scroll) el.scrollIntoView({ block: "nearest" });
  }
}

function select(url, scroll) {
  chosen = true;
  selected = url;
  showSelected(scroll);
}

function move(by) {
  const all = rows();
  if (!all.length) return;
  const at = all.findIndex((r) => r.url === selected);
  const to = Math.max(0, Math.min(all.length - 1, at + by));
  select(all[to].url, true);
  if (to === 0 && by < 0) $("main").scrollTop = 0;
  if (!$("reader").hidden) read();
}

// ---- the text of a page

let reading = "";
async function read() {
  const r = row();
  if (!r) return;
  const url = r.url;
  const reader = $("reader");
  reading = url;
  const head = h(
    "header",
    null,
    h("div", null, h("h2", null, r.title || r.url), h("div", { class: "meta" }, h("span", { class: "host" }, r.host), r.by ? by(r.by) : "")),
    h("button", { type: "button", onclick: () => act("/api/open", same(url)) }, "Open", h("kbd", null, "Enter")),
    h("button", { type: "button", class: "quiet", "aria-label": "Close", onclick: closeReader }, h("kbd", null, "Esc")),
  );
  if (reader.hidden) {
    reader.hidden = false;
    document.body.classList.add("reading");
    showSelected(true);
  }
  const body = h("div", { class: "text" }, h("p", { class: "quiet" }, "Reading the page"));
  reader.replaceChildren(head, body);
  keys();
  let page;
  try {
    page = await ask("/api/read", same(url));
  } catch (e) {
    page = { parts: [], problem: e.message };
  }
  if (reading !== url) return;
  const text = pageText(page.parts);
  const note = page.whole ? null : h("p", { class: "note" }, page.problem ? `The page could not be read: ${page.problem}.` : "The page was not read.", text.length ? " This is what the search engine says about it." : "");
  body.replaceChildren(...[note, ...text].filter(Boolean));
  body.scrollTop = 0;
  body.querySelector("mark")?.scrollIntoView({ block: "center" });
}

function closeReader() {
  reading = "";
  $("reader").hidden = true;
  document.body.classList.remove("reading");
  keys();
}

// ---- old searches

let listed = 0;
let searches = [];
let inList = -1;
let toRemove = "";

async function loadList() {
  listed = Date.now();
  const words = $("filter").value;
  let answer;
  try {
    answer = await ask("/api/list", { words });
  } catch {
    return;
  }
  if (words !== $("filter").value) return;
  searches = answer.searches;
  showList();
}

function when(date) {
  const days = Math.round((new Date(new Date().toDateString()) - new Date(`${date}T00:00`)) / 864e5);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days < 7) return "This week";
  return new Date(`${date}T12:00`).toLocaleDateString(undefined, { month: "long", year: "numeric" });
}

function showList() {
  inList = Math.min(inList, searches.length - 1);
  let group = "";
  const filtered = $("filter").value.trim() !== "";
  const out = [];
  searches.forEach((s, i) => {
    const g = filtered ? "Found" : when(s.date);
    if (g !== group) out.push(h("h2", null, (group = g)));
    const on = s.name === now?.name;
    out.push(
      h(
        "a",
        { href: "#", class: `${on ? "on" : ""}${i === inList ? " at" : ""}`, tabindex: "-1", "aria-current": on ? "true" : null, title: s.text || "No answer yet", onclick: (e) => (e.preventDefault(), go(s.name)) },
        h("span", null, s.question),
        toRemove === s.name ? h("small", { class: "sure" }, "Delete again") : s.status === "open" ? h("small", null, "open") : null,
      ),
    );
  });
  if (!searches.length) out.push(h("p", null, filtered ? "Nothing found." : "No search yet."));
  $("list").replaceChildren(...out);
  $("list").querySelector(".at")?.scrollIntoView({ block: "nearest" });
}

function openList() {
  document.body.classList.add("listing");
  inList = Math.max(0, searches.findIndex((s) => s.name === now?.name));
  showList();
  $("filter").focus();
  $("filter").select();
}

function closeList() {
  document.body.classList.remove("listing");
  inList = -1;
  toRemove = "";
  $("filter").blur();
  showList();
}

function go(name) {
  closeList();
  if (name && name !== now?.name) act("/api/go", { name });
}

$("filter").addEventListener("focus", () => {
  if (!document.body.classList.contains("listing")) openList();
});
$("filter").addEventListener("input", () => {
  inList = 0;
  toRemove = "";
  loadList();
});
$("filter").addEventListener("keydown", (e) => {
  const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
  if (step) {
    inList = Math.max(0, Math.min(searches.length - 1, inList + step));
    toRemove = "";
    showList();
  } else if (e.key === "Enter") go(searches[inList]?.name);
  else if (e.key === "Escape") {
    if ($("filter").value) {
      $("filter").value = "";
      loadList();
    }
    closeList();
  } else if (e.key === "Delete") {
    const s = searches[inList];
    if (!s) return;
    if (toRemove === s.name) {
      toRemove = "";
      act("/api/remove", { name: s.name }, "Deleted").then(loadList);
    } else {
      toRemove = s.name;
      showList();
    }
  } else return;
  e.preventDefault();
  e.stopPropagation();
});

// ---- one line to type in

const FORMS = {
  new: { what: "New search", hint: "What do you want to know?", done: "", run: (words) => act("/api/new", { words }) },
  more: { what: "Search more", hint: "Other words for the same question", run: (words) => act("/api/more", { words }, "Searching. Then a brings the answer up to date.") },
  ask: { what: "Ask Claude", hint: "A question about this search, or what the answer should say", run: (words) => act("/api/ask", { words }, "Claude has it.") },
};
let form = "";

function type(name) {
  if (name !== "new" && !now) return;
  form = name;
  $("what").textContent = FORMS[name].what;
  $("words").placeholder = FORMS[name].hint;
  $("words").value = "";
  $("form").hidden = false;
  $("words").focus();
  keys();
}

function closeForm() {
  form = "";
  $("form").hidden = true;
  $("words").blur();
  keys();
}

$("form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const words = $("words").value.trim();
  if (!words) return;
  const run = FORMS[form].run;
  if (await run(words)) closeForm();
});
$("words").addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  e.stopPropagation();
  if (now) closeForm();
  else $("words").value = "";
});

// ---- keys

const KEYS = [
  ["↑ ↓ or j k", "go through the sources"],
  ["1 to 9", "go to this source and read it"],
  ["Space", "read the page here, at the quote; Space again scrolls"],
  ["Enter", "open the page in the browser, at the quote"],
  ["s", "keep a page as a source of your own ★"],
  ["x", "remove a page"],
  ["/", "search more with other words"],
  ["a", "Claude brings the answer up to date"],
  ["c", "ask Claude something"],
  ["d", "dig deeper with several agents"],
  ["n", "new search"],
  ["h", "old searches; Enter opens one, Delete twice deletes it"],
  ["g", "the question on Google"],
  ["y", "copy the answer"],
  ["q", "close this search and its Claude"],
];

function keys() {
  const show = form
    ? [["Enter", "go"], ...(now ? [["Esc", "back"]] : [])]
    : reading
      ? [["Space", "scroll"], ["↑↓", "next page"], ["Enter", "open"], ["s", "keep"], ["Esc", "back"]]
      : now
        ? [["Space", "read"], ["Enter", "open"], ["/", "search more"], ["a", now.answer ? "update" : "answer"], ["c", "ask Claude"], ["n", "new"], ["h", "old searches"], ["?", "all keys"]]
        : [];
  const send = { Space: " ", "↑↓": "ArrowDown", Esc: "Escape" };
  $("keys").replaceChildren(
    ...show.map(([k, what]) =>
      h("button", { type: "button", tabindex: "-1", onclick: () => (form ? (k === "Enter" ? $("form").requestSubmit() : closeForm()) : press(send[k] ?? k)) }, h("kbd", null, k), what),
    ),
  );
}

function help(show) {
  const el = $("help");
  el.replaceChildren(h("div", null, h("h2", null, "Keys"), h("dl", null, KEYS.map(([k, what]) => [h("dt", null, h("kbd", null, k)), h("dd", null, what)]))));
  el.hidden = !show;
}
$("help").addEventListener("click", () => help(false));

function press(k) {
  if (!$("help").hidden) return help(false), true;
  const text = $("reader").querySelector(".text");
  const s = row();
  if (reading) {
    const page = text.clientHeight * 0.85;
    const by = { " ": page, PageDown: page, PageUp: -page }[k];
    if (by) return text.scrollBy({ top: by, behavior: "smooth" }), true;
    if (k === "Home") return (text.scrollTop = 0), true;
    if (k === "End") return (text.scrollTop = text.scrollHeight), true;
    if (k === "Escape") return closeReader(), true;
  }
  if (/^[1-9]$/.test(k)) {
    const source = now?.sources.find((x) => x.n === Number(k));
    if (source) select(source.url, true), read();
    return true;
  }
  switch (k) {
    case "ArrowDown":
    case "j":
      move(1);
      break;
    case "ArrowUp":
    case "k":
      move(-1);
      break;
    case "PageDown":
    case "PageUp":
      $("main").scrollBy({ top: (k === "PageUp" ? -0.85 : 0.85) * $("main").clientHeight, behavior: "smooth" });
      break;
    case "Home":
      move(-1e6);
      break;
    case "End":
      move(1e6);
      break;
    case " ":
      if (s) read();
      break;
    case "Enter":
      if (s) act("/api/open", same(s.url));
      break;
    case "s":
      if (s) act("/api/keep", same(s.url), s.kept ? "Not kept any more" : "Kept as a source");
      break;
    case "x":
      if (s) removePage(s);
      break;
    case "/":
      type("more");
      break;
    case "n":
      type("new");
      break;
    case "c":
      type("ask");
      break;
    case "h":
      openList();
      break;
    case "a":
      if (now) act("/api/again", null, "Claude has it.");
      break;
    case "d":
      if (now) act("/api/deep", null, "Claude digs deeper; that takes some minutes.");
      break;
    case "g":
      if (now) act("/api/google");
      break;
    case "y":
      if (now?.answer) copy();
      break;
    case "q":
      act("/api/close").then(() => window.close());
      break;
    case "?":
      help(true);
      break;
    default:
      return false;
  }
  return true;
}

function removePage(s) {
  const all = rows();
  const at = all.indexOf(s);
  act("/api/drop", same(s.url), "Removed").then((ok) => {
    if (!ok) return;
    closeReader();
    selected = (all[at + 1] ?? all[at - 1])?.url ?? "";
    showSelected(true);
  });
}

async function copy() {
  const list = now.sources.map((s) => `[${s.n}] ${s.title} ${s.url}`).join("\n");
  try {
    await navigator.clipboard.writeText(`${now.answer}\n\n${list}\n`);
    toast("Copied, with the sources");
  } catch {
    toast("The browser does not let this page copy.", true);
  }
}

document.addEventListener("keydown", (e) => {
  if (e.ctrlKey || e.altKey || e.metaKey || e.isComposing || /^(INPUT|TEXTAREA)$/.test(e.target.tagName)) return;
  if (press(e.key)) e.preventDefault();
});
$("main").addEventListener("scroll", hideCard, { passive: true });
$("main").addEventListener("mousedown", () => document.body.classList.contains("listing") && closeList());

// ---- start

(async () => {
  const code = new URLSearchParams(location.hash.slice(1)).get("c");
  history.replaceState(null, "", "/");
  key = sessionStorage.getItem("key") ?? "";
  if (code) {
    try {
      key = (await ask("/api/start", { code })).key;
      sessionStorage.setItem("key", key);
    } catch {
      // Opened a second time: the key of before may do.
    }
  }
  keys();
  follow();
  loadList();
})();
