"use strict";

// ---- small helpers

const $ = (id) => document.getElementById(id);
const pathName = (path) => JSON.stringify(path);
const isTable = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const isHidden = (v) => isTable(v) && v.hidden === true;

function h(tag, props, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props ?? {})) {
    if (value === undefined || value === null || value === false) continue;
    if (key.startsWith("on")) el.addEventListener(key.slice(2), value);
    else if (key === "class") el.className = value;
    else if (key === "value" || key === "checked" || key === "disabled") el[key] = value;
    else el.setAttribute(key, value === true ? "" : value);
  }
  el.append(...children.flat(3).filter((c) => c !== undefined && c !== null && c !== false));
  return el;
}

const ICONS = {
  right: "M6 3.5 10.5 8 6 12.5",
  back: "M3 6.5h6.5a3.5 3.5 0 0 1 0 7H6M3 6.5 6 3.5M3 6.5l3 3",
  remove: "M4 4l8 8M12 4l-8 8",
  up: "M8 12.5v-9M4.5 7 8 3.5 11.5 7",
  down: "M8 3.5v9M4.5 9 8 12.5 11.5 9",
  add: "M8 3v10M3 8h10",
};

function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("class", "icon");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("d", ICONS[name]);
  svg.append(path);
  return svg;
}

const quiet = (name, title, onclick, disabled) =>
  h("button", { class: "quiet", type: "button", title, "aria-label": title, onclick, disabled }, icon(name));

// `code` in backticks.
const prose = (text) => (text ?? "").split("`").map((part, i) => (i % 2 ? h("code", null, part) : part));

function same(a, b) {
  if (Array.isArray(a) && Array.isArray(b)) return a.length === b.length && a.every((v, i) => same(v, b[i]));
  if (isTable(a) && isTable(b)) {
    const keys = Object.keys(a);
    return keys.length === Object.keys(b).length && keys.every((k) => k in b && same(a[k], b[k]));
  }
  return a === b;
}

// As one would write it in the file.
function toml(v) {
  if (isHidden(v)) return "hidden";
  if (Array.isArray(v)) return `[${v.map(toml).join(", ")}]`;
  if (isTable(v)) {
    const key = (k) => (/^[\w-]+$/.test(k) ? k : JSON.stringify(k));
    const all = Object.entries(v).map(([k, v]) => `${key(k)} = ${toml(v)}`);
    return all.length ? `{ ${all.join(", ")} }` : "{}";
  }
  return typeof v === "string" ? JSON.stringify(v) : String(v);
}

// A text alone needs no quotes if it cannot be read as anything else.
const plain = (v) => (typeof v === "string" && /^[^\d[{"'+\-.]/.test(v) && !/^(true|false|inf|nan)$/.test(v) ? v : toml(v));

function short(v) {
  if (typeof v === "boolean") return v ? "on" : "off";
  if (Array.isArray(v) && v.some(isTable)) return String(v.length);
  const text = typeof v === "string" ? v || "nothing" : Array.isArray(v) && !v.length ? "nothing" : toml(v);
  return text.length > 40 ? `${text.slice(0, 38)}…` : text;
}

// ---- what the server knows

let all = null;
let key = "";
let undone = [];
/** Folded out, by place. */
const open = new Set();
/** The entry that is being made. */
let draft = null;
let query = "";
let section = "";

class Failed extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

async function ask(path, body) {
  let answer;
  try {
    answer = await fetch(path, {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Magic-Key": key },
      body: JSON.stringify(body ?? {}),
    });
  } catch {
    stopped();
    throw new Failed(0, "The server has stopped.");
  }
  const json = await answer.json();
  if (!answer.ok) throw new Failed(answer.status, json.error);
  return json;
}

function stopped() {
  if (document.querySelector(".over")) return;
  document.body.append(
    h("div", { class: "over" }, h("h2", null, "The settings are closed"), h("p", null, "Run ", h("code", null, "magic settings"), " to open them again.")),
  );
}

/** Reads and changes one config file; a draft has the same methods. */
class Live {
  constructor(doc) {
    this.doc = doc;
    this.id = doc;
  }
  get data() {
    return all.docs[this.doc];
  }
  get(path) {
    return path.reduce((v, step) => (v === undefined || v === null ? undefined : v[step]), this.data.value);
  }
  /** The file that says so, if it is a value of its own there. */
  file(path) {
    const at = this.data.from[pathName(path)];
    return at === undefined ? undefined : this.data.files[at];
  }
  under(path) {
    return this.data.under[pathName(path)];
  }
  /** `more`: another change belongs to it, so there is nothing to say yet. */
  async change(op, path, value, more) {
    const was = this.get(path) ?? null;
    const done = await ask("/api/edit", { doc: this.doc, path, op, value: value ?? null, was });
    all = done.all;
    undone.push([done.undo]);
    if (undone.length > 100) undone.shift();
    if (more) return;
    render();
    toast(["Saved in ", h("code", null, done.file), done.note ? [". ", prose(done.note)] : ""], undo);
  }
}

class Draft {
  constructor(value) {
    this.value = value;
    this.id = "draft";
  }
  get(path) {
    return path.reduce((v, step) => (v === undefined || v === null ? undefined : v[step]), this.value);
  }
  file() {}
  under() {}
  async change(op, path, value) {
    const last = path.at(-1);
    let at = this.value;
    path.slice(0, -1).forEach((step, i) => {
      at[step] ??= typeof path[i + 1] === "number" ? [] : {};
      at = at[step];
    });
    if (op === "set" || op === "table") at[last] = value;
    else if (op === "add") (at[last] ??= []).push(value);
    else if (op === "move") at.splice(value, 0, at.splice(last, 1)[0]);
    else if (Array.isArray(at)) at.splice(last, 1);
    else delete at[last];
    render();
  }
}

/** One change after the other. */
let queue = Promise.resolve(true);
function run(row, work) {
  queue = queue.then(() => attempt(row, work));
  return queue;
}

/** Runs a change; what is wrong with it shows in its row. */
async function attempt(row, work) {
  row?.classList.add("busy");
  row?.querySelectorAll(":scope > .error").forEach((e) => e.remove());
  try {
    await work();
    return true;
  } catch (e) {
    row?.classList.remove("busy");
    if (e.status === 409) {
      await load();
      toast("The file has changed in the meantime. This is what it says now; nothing was saved.", null, true);
    } else if (row?.isConnected) row.append(h("div", { class: "error", role: "alert" }, `Not saved: ${e.message}`));
    else toast(`Not saved: ${e.message}`, null, true);
    return false;
  }
}

async function undo() {
  await run(null, async () => {
    const ids = undone.pop();
    if (!ids) return;
    for (const id of ids.toReversed()) all = (await ask("/api/undo", { id })).all;
    render();
    toast("Taken back.");
  });
}

/** Makes one step to take back of the last two. */
function joinUndo() {
  const last = undone.pop();
  undone.push([...(undone.pop() ?? []), ...last]);
}

let toastTimer;
function toast(what, back, bad) {
  const el = $("toast");
  el.className = bad ? "bad" : "";
  el.replaceChildren(h("div", { class: "about" }, what), back ? h("button", { type: "button", onclick: back }, "Undo") : h("span"));
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (el.hidden = true), back ? 9000 : 6000);
}

async function load() {
  all = await ask("/api/all");
  render();
}

// ---- controls: (store, path, field, value, save) -> element; save(value) or save(undefined) for none

const unsetValue = (field) => (field.default === undefined || field.default === "" ? undefined : field.default);

function textInput(field, value, save, props) {
  const input = h("input", {
    class: "field",
    type: "text",
    spellcheck: "false",
    autocomplete: "off",
    placeholder: field.default === undefined || field.default === "" ? "not set" : String(field.default),
    value: value ?? "",
    ...props,
  });
  const names = suggestions(field);
  if (names) input.setAttribute("list", names);
  const done = () => {
    if (input.value === (value ?? "")) return;
    // An empty text says something of its own only where there would be another one.
    save(input.value === "" && unsetValue(field) === undefined ? undefined : input.value);
  };
  input.addEventListener("change", done);
  return input;
}

const lists = new Map();
// A name such as `accent` stands for a color of the theme in use.
const shown = (color) => (all.colors && Object.hasOwn(all.colors, color) ? all.colors[color] : color);

function suggestions(field) {
  let values = field.suggest;
  let id = typeof values === "string" ? values : undefined;
  if (field.type === "action") {
    id = "actions";
    values = all.actions;
  }
  if (typeof values === "string") values = all.suggest[values];
  if (!values) return undefined;
  id = `list-${id ?? values.join("-").replace(/\W+/g, "-")}`;
  if (!lists.has(id)) {
    const option = (v) => (typeof v === "string" ? h("option", { value: v }) : h("option", { value: v.action }, v.words));
    lists.set(id, h("datalist", { id }, values.map(option)));
    document.body.append(lists.get(id));
  }
  return id;
}

function longInput(field, value, save) {
  const area = h("textarea", { class: "mono", rows: 1, spellcheck: "false", placeholder: field.default || "not set" });
  area.value = value ?? "";
  const fit = () => {
    area.style.height = "auto";
    area.style.height = `${area.scrollHeight + 2}px`;
  };
  area.addEventListener("input", fit);
  requestAnimationFrame(fit);
  area.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      area.blur();
    }
  });
  area.addEventListener("change", () => save(area.value === "" ? undefined : area.value));
  return area;
}

function numberInput(field, value, save, props) {
  const input = h("input", {
    class: "field number",
    type: "number",
    min: field.min,
    max: field.max,
    step: field.step ?? (field.type === "int" ? 1 : "any"),
    placeholder: field.default ?? "–",
    value: value ?? "",
    ...props,
  });
  input.addEventListener("change", () => {
    if (input.value === "" && input.validity.badInput) return;
    save(input.value === "" ? undefined : Number(input.value));
  });
  return input;
}

const controls = {
  bool(field, value, save) {
    const now = value ?? field.default;
    if (now === undefined) {
      return controls.choice({ ...field, options: ["on", "off"] }, undefined, (v) => save(v === "on"));
    }
    return h("input", { class: "switch", type: "checkbox", role: "switch", checked: now, "aria-label": field.title, onchange: (e) => save(e.target.checked) });
  },
  int(field, value, save) {
    const input = numberInput(field, value, save, { "aria-label": field.title });
    const unit = field.unit && h("span", { class: "unit" }, field.unit);
    if (field.min === undefined || field.max === undefined || (field.max - field.min) / (field.step ?? 1) > 200) return [input, unit];
    const slider = h("input", {
      type: "range",
      min: field.min,
      max: field.max,
      step: field.step ?? 1,
      "aria-label": field.title,
      oninput: () => (input.value = slider.value),
      onchange: () => save(Number(slider.value)),
    });
    slider.value = value ?? field.default ?? field.min;
    return [slider, input, unit];
  },
  number: (...args) => controls.int(...args),
  text: (field, value, save) => textInput(field, value, save, { "aria-label": field.title }),
  path: (field, value, save) => textInput(field, value, save, { "aria-label": field.title, class: "field mono" }),
  regex: (field, value, save) => controls.path(field, value, save),
  action: (field, value, save) => controls.path(field, value, save),
  command: (field, value, save) => longInput(field, value, save),
  time: (field, value, save) => h("input", { class: "field number", type: "time", "aria-label": field.title, value: value ?? field.default ?? "", onchange: (e) => save(e.target.value || undefined) }),
  any(field, value, save) {
    const raw = isTable(value) && "$raw" in value ? value.$raw : value === undefined ? "" : plain(value);
    const text = field.default === undefined ? undefined : plain(field.default);
    return longInput({ ...field, default: text }, raw, (v) => save(v === undefined ? undefined : { $raw: v }));
  },
  color(field, value, save) {
    const now = value ?? field.default ?? "";
    const real = shown(now);
    const hex = /^#[\da-f]{3}$/i.test(real) ? real.replace(/[\da-f]/gi, "$&$&") : real;
    const fill = h("i");
    fill.style.background = hex;
    const picker = h("input", {
      type: "color",
      "aria-label": `${field.title}: pick`,
      value: /^#[\da-f]{6}/i.test(hex) ? hex.slice(0, 7) : "#000000",
      oninput: () => (fill.style.background = picker.value + hex.slice(7)),
      onchange: () => save(picker.value + hex.slice(7)),
    });
    return h("div", { class: "pair color" }, h("span", { class: "swatch" }, fill, picker), textInput(field, value, save, { class: "field mono", "aria-label": field.title }));
  },
  choice(field, value, save) {
    const now = value ?? field.default;
    const names = typeof field.options === "string" ? all.suggest[field.options] : field.options;
    if (names.length > 4) {
      const options = names.map((o) => h("option", { value: o }, o));
      const select = h("select", { "aria-label": field.title, onchange: (e) => save(e.target.value || undefined) }, now === undefined && h("option", { value: "" }, "not set"), options);
      select.value = now ?? "";
      return select;
    }
    const name = `choice-${Math.random()}`;
    const one = (o) => h("label", null, h("input", { type: "radio", name, checked: o === now, onchange: () => save(o) }), o);
    return h("div", { class: "parts", role: "radiogroup", "aria-label": field.title }, names.map(one));
  },
  numbers(field, value, save) {
    const now = Array.isArray(value) ? value : [];
    const inputs = field.parts.map((part, i) =>
      numberInput({ type: "number", step: field.step, default: field.default?.[i] ?? part }, now[i], () => {
        const values = inputs.map((input, i) => (input.value === "" ? field.default?.[i] : Number(input.value)));
        if (inputs.every((input) => input.value === "")) save(undefined);
        else if (values.every((v) => v !== undefined)) save(values);
      }, { title: part, "aria-label": `${field.title}: ${part}` }),
    );
    return h("div", { class: "pair" }, inputs, field.unit && h("span", { class: "unit" }, field.unit));
  },
};

const simple = (field) => field.type in controls;

function chip(field, value) {
  if (isHidden(value)) return h("span", { class: "chip" }, "hidden");
  const color = field.of === "color" && h("span", { class: "swatch small" }, h("i"));
  if (color) color.firstChild.style.background = shown(value);
  return h("span", { class: `chip${field.of === "command" ? " mono" : ""}`, title: value }, color, typeof value === "string" ? value : toml(value));
}

/** A list is a row of chips until one wants to change it. */
function listControl(field, value, save, place) {
  const from = value ?? field.default ?? [];
  const items = Array.isArray(from) ? from : [from];
  const done = (next) => save(field.single && next.length === 1 ? next[0] : next);
  if (!open.has(place)) {
    const edit = h("button", { class: "button", type: "button", onclick: () => fold(place, true) }, items.length ? "Edit" : "Add");
    return h("div", { class: "chips" }, items.map((v) => chip(field, v)), edit);
  }
  const one = { ...field, type: field.of ?? "text", default: undefined, title: field.title };
  const move = (i, to) => {
    const next = [...items];
    next.splice(to, 0, next.splice(i, 1)[0]);
    done(next);
  };
  const item = (v, i) =>
    h("div", { class: "item" },
      isHidden(v)
        ? h("input", { class: "field", disabled: true, value: "hidden: it looks like a secret" })
        : controls[one.type](one, v, (next) => done(next === undefined ? items.filter((_, j) => j !== i) : items.with(i, next))),
      quiet("up", "Up", () => move(i, i - 1), i === 0),
      quiet("down", "Down", () => move(i, i + 1), i === items.length - 1),
      quiet("remove", "Remove", () => done(items.filter((_, j) => j !== i))));
  const add = h("div", { class: "item", "data-add": "" }, controls[one.type]({ ...one, default: undefined }, undefined, (v) => v !== undefined && done([...items, v])));
  add.querySelector("input, textarea")?.setAttribute("placeholder", "add one");
  return h("div", { class: "items" }, items.map(item), add, h("div", null, h("button", { class: "button", type: "button", onclick: () => fold(place, false) }, "Done")));
}

// ---- rows

function fold(place, on) {
  if (on) open.add(place);
  else open.delete(place);
  render();
}

/** `path` up to the place that has a file of its own. */
function fileOf(store, path) {
  for (let n = path.length; n > 0; n--) {
    const file = store.file(path.slice(0, n));
    if (file) return file;
  }
  return undefined;
}

const base = (file) => file.path.split("/").at(-1);

function row(store, field, path, crumb) {
  const value = store.get(path);
  const place = store.id + pathName(path);
  const file = value === undefined ? undefined : fileOf(store, path);
  const theme = file?.kind === "theme";
  const changed = value !== undefined && !same(value, field.default);
  const listOpen = field.type === "list" && open.has(place);
  const wide = field.type === "command" || field.type === "any" || listOpen || (field.type === "list" && field.of === "command") || field.type === "map";
  const el = h("div", { class: `row${changed ? " set" : ""}${value === undefined ? " unset" : ""}${wide ? " wide" : ""}`, "data-place": place });
  const save = (next) => run(el, () => {
    if (next !== undefined) return store.change("set", path, next);
    return value === undefined ? render() : store.change("remove", path);
  });
  let control;
  if (isHidden(value)) {
    control = h("input", { class: "field", type: "password", autocomplete: "off", placeholder: "hidden: type a new one", onchange: (e) => e.target.value && save(e.target.value) });
  } else if (field.type === "list") control = listControl(field, value, save, place);
  else if (field.type === "map") control = mapControl(store, field, path, el);
  else control = controls[field.type](field, value, save);
  const under = store.under(path) ?? field.default;
  const back = value !== undefined && !theme && !same(value, under) && store instanceof Live && field.type !== "map" && !(field.required && under === undefined) &&
    quiet("back", under === undefined ? "Take it out" : `Back to ${short(under)}`, () => run(el, () => store.change("remove", path)));
  const meta = [h("span", { class: "mono" }, String(path.at(-1)))];
  if (file) meta.push(theme ? " from the theme" : ` in ${base(file)}`);
  if (changed && field.default !== undefined) meta.push(`, normally ${short(field.default)}`);
  el.append(
    h("div", null,
      crumb && h("div", { class: "crumb" }, crumb),
      h("div", { class: "name" }, marked(field.title), field.required && store instanceof Draft ? h("span", { class: "unit" }, " needed") : "", store instanceof Live && h("span", { class: "meta" }, meta)),
      field.about && h("div", { class: "about" }, prose(field.about))),
    h("div", { class: "control" }, control, back),
  );
  return el;
}

/** Names of one's own with a value each. */
function mapControl(store, field, path, el) {
  const value = store.get(path) ?? {};
  const one = { type: field.of, title: field.title };
  const items = Object.entries(value).map(([name, v]) => {
    const change = (next) => run(el, () => store.change(next === undefined ? "remove" : "set", [...path, name], next));
    const control = isHidden(v) ? h("input", { class: "field", disabled: true, value: "hidden" }) : controls[one.type](one, v, change);
    const fixed = store.file([...path, name])?.kind === "theme";
    return h("div", { class: "item" }, h("input", { class: "field mono", disabled: true, value: name, title: name }), control, !fixed && quiet("remove", `Remove ${name}`, () => change(undefined)));
  });
  let next;
  const name = h("input", { class: "field mono", placeholder: "name", "aria-label": "Name", spellcheck: "false" });
  const add = () => name.value.trim() && next !== undefined && run(el, () => store.change("set", [...path, name.value.trim()], next));
  const control = controls[one.type](one, undefined, (v) => {
    next = v;
    add();
  });
  name.addEventListener("change", add);
  return h("div", { class: "items" }, items, h("div", { class: "item", "data-add": "" }, name, control, h("span", { class: "unit" }, one.type === "bool" ? "" : "Enter adds it")));
}

/** The rows of a table; long ones show first what is set. */
function rows(store, fields, path, brief) {
  const isSet = (f) => store.get([...path, f.key]) !== undefined;
  const place = `${store.id}${pathName(path)}all`;
  const some = brief && fields.length > 6 && !open.has(place);
  const shown = some ? fields.filter((f, i) => isSet(f) || f.required || (i < 3 && !fields.some(isSet))) : fields;
  const out = shown.map((f) => fieldBlock(store, f, [...path, f.key]));
  if (some && shown.length < fields.length) {
    out.push(h("div", { class: "more" }, h("button", { class: "button", type: "button", onclick: () => fold(place, true) }, `${fields.length - shown.length} more settings`)));
  }
  return out;
}

function fieldBlock(store, field, path) {
  if (simple(field) || field.type === "list" || (field.type === "map" && field.of)) return row(store, field, path);
  const place = store.id + pathName(path);
  const on = open.has(place);
  const value = store.get(path);
  const count = value === undefined ? 0 : Object.keys(value).length;
  const rest = field.type === "table" ? (count ? `${count} set` : "") : count ? `${count}` : "none";
  const top = h("button", { class: "fold", type: "button", "aria-expanded": String(on), onclick: () => fold(place, !on) },
    icon("right"), h("span", { class: "name" }, field.title), h("span", { class: "rest" }, rest));
  const inner = () =>
    field.type === "table" ? rows(store, field.fields, path) : entries(store, field, path);
  return h("div", { class: "nest" }, top, on && [field.about && h("p", { class: "about", style: null }, prose(field.about)), h("div", { class: "inner" }, inner())]);
}

function entryName(field, value, name, i) {
  if (name !== undefined) return name;
  const parts = (field.label ?? []).map((k) => value?.[k]).filter((v) => v !== undefined && v !== "" && !isHidden(v));
  return parts.length ? parts.map((v) => (typeof v === "string" ? v : toml(v))).join(" · ") : `${field.item ?? "entry"} ${i + 1}`;
}

function entry(store, field, path, crumb, count) {
  const value = store.get(path);
  const last = path.at(-1);
  const listed = typeof last === "number";
  const place = store.id + pathName(path);
  const on = open.has(place);
  const name = entryName(field, value, listed ? undefined : last, last);
  const rest = Object.entries(value ?? {})
    .filter(([k]) => !(field.label ?? []).includes(k))
    .map(([k, v]) => `${field.fields.find((f) => f.key === k)?.title ?? k}: ${short(v)}`)
    .slice(0, 3);
  const el = h("div", { class: "entry", "data-place": place });
  const act = (op, to) => run(el, () => store.change(op, path, to));
  const color = typeof value?.color === "string" && h("span", { class: "swatch small" }, h("i"));
  if (color) color.firstChild.style.background = shown(value.color);
  el.append(
    h("div", { class: "top" },
      h("button", { class: "fold", type: "button", "aria-expanded": String(on), onclick: () => fold(place, !on) },
        icon("right"), color, h("span", { class: "name" }, marked(name)), h("span", { class: "rest" }, crumb ?? rest.join(", "))),
      listed && count > 1 && [
        quiet("up", "Up", () => act("move", last - 1), last === 0),
        quiet("down", "Down", () => act("move", last + 1), last === count - 1)],
      quiet("remove", `Remove ${name}`, () => act("remove"))),
    on ? h("div", { class: "inner" }, rows(store, field.fields, path, true)) : "",
  );
  return el;
}

/** The entries of a `[[..]]` or of a table of tables, and a way to add one. */
function entries(store, field, path) {
  const value = store.get(path) ?? (field.type === "map" ? {} : []);
  const item = field.item ?? "entry";
  if (field.type === "map") {
    const name = h("input", { class: "field", placeholder: `name of the ${item}`, "aria-label": `Name of the ${item}`, spellcheck: "false" });
    const more = h("form", { class: "more" }, name, h("button", { class: "button" }, icon("add"), `Add ${item}`));
    more.addEventListener("submit", (e) => {
      e.preventDefault();
      const at = [...path, name.value.trim()];
      if (!name.value.trim() || store.get(at) !== undefined) return;
      open.add(store.id + pathName(at));
      run(more, () => store.change("table", at, {}));
    });
    return [...Object.keys(value).map((k) => entry(store, field, [...path, k])), more];
  }
  // One alone may be written without a list.
  const list = Array.isArray(value) ? value : [];
  const place = store.id + pathName(path);
  const inside = draft?.place === place;
  const more = h("div", { class: "more" }, h("button", { class: "button", type: "button", onclick: () => startDraft(place) }, icon("add"), `Add ${item}`));
  return [...list.map((_, i) => entry(store, field, [...path, i], undefined, list.length)), inside ? draftCard(store, field, path) : more];
}

// ---- something new

function startDraft(place) {
  draft = { place, store: new Draft({}) };
  render();
  document.querySelector(".draft input, .draft textarea")?.focus();
}

function draftCard(store, field, path) {
  const mine = draft.store;
  // The draft of an entry inside a draft would need a place of its own.
  const fields = field.fields.filter((f) => simple(f) || f.type === "list" || f.required);
  fields.sort((a, b) => Boolean(b.required) - Boolean(a.required));
  const el = h("div", { class: "draft" });
  const ready = field.fields.every((f) => !f.required || mine.get([f.key]) !== undefined) && Object.keys(mine.value).length > 0;
  const add = () => run(el, async () => {
    const value = mine.value;
    draft = null;
    const at = store.get(path)?.length ?? 0;
    open.add(store.id + pathName([...path, at]));
    try {
      await store.change("add", path, value);
    } catch (e) {
      draft = { place: store.id + pathName(path), store: mine };
      throw e;
    }
  });
  el.append(
    h("div", { class: "title" }, `New ${field.item ?? "entry"}`),
    ...fields.map((f) => (f.type === "tables" ? row(mine, { ...f, type: "any", about: `A list of tables, such as ${sample(f)}.` }, [f.key]) : row(mine, f, [f.key]))),
    h("div", { class: "end" },
      h("button", { class: "button main", type: "button", disabled: !ready, onclick: add }, "Add"),
      h("button", { class: "button", type: "button", onclick: () => ((draft = null), render()) }, "Cancel"),
      !ready && h("span", { class: "hint" }, "Fill in what is needed.")),
  );
  return el;
}

function sample(field) {
  const parts = field.fields.filter((f) => f.required).map((f) => `${f.key} = ${f.type === "any" ? "{ .. }" : '".."'}`);
  return `\`[{ ${parts.join(", ")} }]\``;
}

// ---- shortcuts

const MODIFIERS = ["super", "ctrl", "alt", "shift"];
const ALIASES = { control: "ctrl", mod1: "alt", logo: "super", mod4: "super", mod5: "altgr" };

function combo(text) {
  const low = text.toLowerCase();
  const parts = low.endsWith("+") ? [...low.slice(0, -1).replace(/\+$/, "").split("+"), "+"] : low.split("+");
  const last = parts.pop();
  const mods = [...new Set(parts.filter(Boolean).map((m) => ALIASES[m] ?? m))].sort();
  return { mods, key: last, name: [...mods, last].join("+") };
}

const isBinding = (v) => typeof v === "string" || (isTable(v) && "action" in v);

function bindings() {
  const out = [];
  const words = new Map((all.keys ?? []).map((k) => [`${k.mode} ${combo(k.combo).name}`, k]));
  const walk = (table, mode, path) => {
    for (const [name, v] of Object.entries(table ?? {})) {
      if (isBinding(v)) out.push({ mode, name, value: v, path: [...path, name], known: words.get(`${mode} ${combo(name).name}`) });
      else if (isTable(v)) walk(v, name, [...path, name]);
    }
  };
  walk(all.docs.cospace?.value.keys, "", ["keys"]);
  return out;
}

const nice = { return: "Enter", bracketleft: "[", bracketright: "]", comma: ",", period: ".", slash: "/", backslash: "\\", minus: "-", equal: "=", semicolon: ";", apostrophe: "'", grave: "`", plus: "+", left: "←", right: "→", up: "↑", down: "↓", space: "Space" };

function caps(name) {
  const { mods, key } = combo(name);
  const cap = (t) => h("kbd", null, nice[t] ?? (t.length === 1 ? t.toUpperCase() : t[0].toUpperCase() + t.slice(1)));
  return h("span", { class: "keys" }, [...MODIFIERS.filter((m) => mods.includes(m)), ...mods.filter((m) => !MODIFIERS.includes(m)), key].map(cap));
}

const KEY_NAMES = {
  " ": "space", Enter: "return", Escape: "escape", Backspace: "backspace", Delete: "delete", Insert: "insert", Home: "home", End: "end", Tab: "tab",
  PageUp: "page_up", PageDown: "page_down", ArrowUp: "up", ArrowDown: "down", ArrowLeft: "left", ArrowRight: "right", PrintScreen: "print", Pause: "pause", ContextMenu: "menu",
  ",": "comma", ".": "period", "/": "slash", "\\": "backslash", ";": "semicolon", "'": "apostrophe", "`": "grave", "-": "minus", "=": "equal", "[": "bracketleft", "]": "bracketright", "+": "plus", "#": "numbersign",
};
const CODE_NAMES = { Comma: "comma", Period: "period", Slash: "slash", Backslash: "backslash", Semicolon: "semicolon", Quote: "apostrophe", Backquote: "grave", Minus: "minus", Equal: "equal", BracketLeft: "bracketleft", BracketRight: "bracketright" };

/** The name of a pressed key as cospace wants it: without what Shift makes of it. */
function pressed(e) {
  if (["Shift", "Control", "Alt", "Meta", "AltGraph", "Dead", "Unidentified", "Process", "OS"].includes(e.key)) return undefined;
  if (/^F\d+$/.test(e.key)) return e.key.toLowerCase();
  if (/^Digit\d$/.test(e.code)) return e.code.slice(5);
  if (/^\p{L}$/u.test(e.key)) return e.key.toLowerCase();
  if (e.shiftKey && CODE_NAMES[e.code]) return CODE_NAMES[e.code];
  return KEY_NAMES[e.key];
}

/** Modifiers to click and a key to press; calls `change` with the combination or nothing. */
function comboInput(start, change) {
  const now = start ? combo(start) : { mods: ["super"], key: "" };
  const mods = new Set(now.mods);
  const boxes = MODIFIERS.map((m) => {
    const box = h("input", { type: "checkbox", checked: mods.has(m), onchange: (e) => (e.target.checked ? mods.add(m) : mods.delete(m), tell()) });
    return h("label", null, box, m[0].toUpperCase() + m.slice(1));
  });
  const input = h("input", { class: "field", placeholder: "press a key", value: now.key, spellcheck: "false", autocomplete: "off", "aria-label": "Key" });
  const tell = () => {
    const last = input.value.trim().toLowerCase();
    const order = [...MODIFIERS.filter((m) => mods.has(m)), ...[...mods].filter((m) => !MODIFIERS.includes(m))];
    change(last ? [...order, last].join("+") : undefined);
  };
  input.addEventListener("keydown", (e) => {
    const name = pressed(e);
    // Tab alone leads on to the next field.
    if (!name || (name === "tab" && !e.ctrlKey && !e.altKey && !e.metaKey)) return;
    e.preventDefault();
    e.stopPropagation();
    const held = { ctrl: e.ctrlKey, alt: e.altKey, shift: e.shiftKey, super: e.metaKey };
    MODIFIERS.forEach((m, i) => {
      if (!held[m]) return;
      mods.add(m);
      boxes[i].firstChild.checked = true;
    });
    input.value = name;
    tell();
  });
  input.addEventListener("input", tell);
  return h("div", { class: "combo" }, boxes, input);
}

function bindingRow(b, crumb) {
  const store = new Live("cospace");
  const place = `keys${pathName(b.path)}`;
  const on = open.has(place);
  const action = isTable(b.value) ? b.value.action : b.value;
  const el = h("div", { class: "entry binding", "data-place": place });
  el.append(h("button", { class: "fold", type: "button", "aria-expanded": String(on), onclick: () => fold(place, !on) },
    icon("right"),
    h("span", { class: "what" }, h("span", { class: "name" }, marked(b.known?.words ?? action)), h("span", { class: "mono" }, action), crumb && h("span", { class: "crumb" }, crumb)),
    caps(b.name)));
  if (!on) return el;
  const parts = isTable(b.value) ? b.value : { action: b.value };
  const change = (row, key, v) => run(row, () => {
    const next = { ...parts, [key]: v };
    if (!v) delete next[key];
    return store.change("set", b.path, next.locked || next.text ? next : next.action);
  });
  const part = (title, about, control, narrow) => {
    const row = h("div", { class: narrow ? "row" : "row wide" });
    row.append(h("div", null, h("div", { class: "name" }, title), about && h("div", { class: "about" }, prose(about))), h("div", { class: "control" }, control(row)));
    return row;
  };
  let next;
  const file = fileOf(store, b.path);
  const under = store.under(b.path);
  const apply = h("button", { class: "button", type: "button", disabled: true }, "Use these keys");
  const clash = h("span", { class: "hint" });
  apply.addEventListener("click", () => run(el, async () => {
    const at = [...b.path.slice(0, -1), next];
    const value = b.value;
    if (combo(next).name === combo(b.name).name) return;
    open.delete(place);
    await store.change("set", clashing(next, b.mode)?.path ?? at, value, true);
    try {
      await store.change("remove", b.path);
      joinUndo();
    } catch (e) {
      render();
      throw e;
    }
  }));
  el.append(h("div", { class: "inner" },
    part("Action", null, (row) => [controls.action({ type: "action", title: "Action" }, parts.action, (v) => v && change(row, "action", v))]),
    part("Keys", null, () => [comboInput(b.name, (name) => {
      next = name;
      const other = name && clashing(name, b.mode);
      apply.disabled = !name || other?.name === b.name;
      const replaced = other && other.name !== b.name ? `Now: ${other.known?.words ?? actionOf(other.value)}. It would be replaced. ` : "";
      clash.textContent = replaced + (name && under !== undefined ? `The old keys do this again: ${short(actionOf(under))}` : "");
    }), apply, clash]),
    part("Your own words for it", null, (row) => controls.text({ title: "Words", default: b.known?.words }, parts.text, (v) => change(row, "text", v))),
    part("Works while the screen is locked", "Only for `spawn`. Anyone at the keyboard can press it then.", (row) =>
      controls.bool({ title: "Works while locked", default: false }, parts.locked, (v) => change(row, "locked", v)), true),
    h("div", { class: "more" },
      h("button", { class: "button", type: "button", onclick: () => run(el, () => store.change("remove", b.path)) }, "Remove"),
      h("span", { class: "hint" }, `In ${file ? base(file) : "the built-in config"}. `, under === undefined ? "" : `Without it, the keys do: ${short(actionOf(under))}`)),
  ));
  return el;
}

const actionOf = (v) => (isTable(v) ? v.action : v);
const clashing = (name, mode) => bindings().find((b) => b.mode === mode && combo(b.name).name === combo(name).name);

function keysGroup() {
  const list = bindings();
  const modes = [...new Set(["", ...list.map((b) => b.mode)])];
  return modes.map((mode) => {
    const place = `keys-${mode}`;
    const mine = list.filter((b) => b.mode === mode);
    return h("div", { class: "card", style: null },
      draft?.place === place
        ? newBinding(mode)
        : h("div", { class: "top" }, h("div", { class: "empty rest" }, mode ? `In the mode ${mode}: ${mine.length}` : `${mine.length} shortcuts`),
            h("button", { class: "button", type: "button", onclick: () => ((draft = { place, action: "" }), render(), document.querySelector(".draft .combo .field")?.focus()) }, icon("add"), "New shortcut")),
      mine.map((b) => bindingRow(b)));
  });
}

function newBinding(mode) {
  const store = new Live("cospace");
  const el = h("div", { class: "draft" });
  const hint = h("span", { class: "hint" });
  const add = h("button", { class: "button main", type: "button", disabled: true }, "Add");
  const mine = draft;
  const check = () => {
    const other = mine.combo && clashing(mine.combo, mode);
    hint.textContent = other ? `Now: ${other.known?.words ?? actionOf(other.value)}. It will be replaced.` : "";
    add.disabled = !mine.combo || !mine.action.trim();
  };
  const action = controls.action({ type: "action", title: "Action" }, mine.action, () => {});
  action.placeholder = "such as spawn firefox, or focus left";
  action.addEventListener("input", () => ((mine.action = action.value), check()));
  add.addEventListener("click", () => run(el, async () => {
    const other = clashing(mine.combo, mode);
    const at = other?.path ?? ["keys", ...(mode ? [mode] : []), mine.combo];
    draft = null;
    try {
      await store.change("set", at, mine.action.trim());
    } catch (e) {
      draft = mine;
      throw e;
    }
  }));
  el.append(
    h("div", { class: "title" }, mode ? `New shortcut in the mode ${mode}` : "New shortcut"),
    h("div", { class: "row wide" }, h("div", { class: "name" }, "Keys"), h("div", { class: "control" }, comboInput(mine.combo, (name) => ((mine.combo = name), check()))),
      h("div", { class: "hint" }, "Shortcuts of cospace itself do not reach this page: choose Super here and press only the key.")),
    h("div", { class: "row wide" }, h("div", { class: "name" }, "What it does"), h("div", { class: "control" }, action)),
    h("div", { class: "end" }, add, h("button", { class: "button", type: "button", onclick: () => ((draft = null), render()) }, "Cancel"), hint),
  );
  return el;
}

// ---- groups, sections, search

const at = (group) => (group.at ? group.at.split(".") : []);
const isList = (group) => group.type === "tables" || group.type === "map";

function groupEl(group) {
  const store = new Live(group.doc);
  const path = at(group);
  let body;
  if (group.type === "keys") body = keysGroup();
  else if (isList(group)) body = h("div", { class: "card" }, entries(store, group, path));
  else if (Array.isArray(store.get(path))) {
    // `[[bar]]` instead of `[bar]`: one for each monitor.
    const field = { ...group, type: "tables", item: group.title.toLowerCase(), label: ["output", "name"] };
    body = h("div", { class: "card" }, entries(store, field, path));
  } else body = h("div", { class: "card" }, rows(store, group.fields, path));
  return h("section", { class: "group", id: `g-${group.id}` },
    h("div", { class: "head" }, h("div", null, h("h3", null, group.title), group.about && h("p", { class: "about" }, prose(group.about)))),
    body);
}

const sections = () => [...new Set(all.groups.map((g) => g.section))];

let words = [];
function marked(text) {
  if (!words.length) return text;
  const safe = words.map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  return String(text).split(new RegExp(`(${safe.join("|")})`, "gi")).map((part, i) => (i % 2 ? h("mark", null, part) : part));
}

/** Everything that can be found: [title, other words, what to show, where]. */
function index() {
  const out = [];
  for (const group of all.groups) {
    const store = new Live(group.doc);
    const crumb = `${group.section} › ${group.title}`;
    const put = (title, more, make, trail) => out.push({ title: title.toLowerCase(), more: `${more} ${trail}`.toLowerCase(), make, group, trail });
    const list = (field, path, trail) => {
      const value = store.get(path);
      const names = Array.isArray(value) ? value.map((_, i) => i) : Object.keys(value ?? {});
      for (const name of names) {
        const one = value[name];
        const about = field.fields.filter((f) => one?.[f.key] !== undefined).map((f) => f.title);
        put(entryName(field, one, typeof name === "string" ? name : undefined, name), `${field.item} ${toml(one)} ${about.join(" ")}`, () => entry(store, field, [...path, name], trail), trail);
      }
    };
    const walk = (fields, path, trail) => {
      for (const f of fields) {
        const here = [...path, f.key];
        if (f.type === "table") walk(f.fields, here, `${trail} › ${f.title}`);
        else if (f.fields) list(f, here, `${trail} › ${f.title}`);
        else {
          const v = store.get(here) ?? f.default;
          const say = v === undefined || isHidden(v) ? "" : toml(v);
          put(f.title, `${f.key} ${f.about ?? ""} ${say} ${[f.options ?? []].flat().join(" ")}`, () => row(store, f, here, trail), trail);
        }
      }
    };
    if (group.type === "keys") {
      for (const b of bindings()) {
        const { mods, key } = combo(b.name);
        put(b.known?.words ?? actionOf(b.value), `${b.name} ${mods.join(" ")} ${key} ${actionOf(b.value)} shortcut key`, () => bindingRow(b, crumb), crumb);
      }
    } else if (isList(group)) list(group, at(group), crumb);
    else if (Array.isArray(store.get(at(group)))) store.get(at(group)).forEach((_, i) => walk(group.fields, [...at(group), i], `${crumb} ${i + 1}`));
    else walk(group.fields, at(group), crumb);
  }
  return out;
}

const MOST = 60;

function results() {
  const found = [];
  for (const one of index()) {
    let score = 0;
    const fits = words.every((w) => {
      const at = one.title.indexOf(w);
      if (at === 0 || one.title[at - 1] === " ") score += 5;
      else if (at > 0) score += 3;
      else if (one.more.includes(w)) score += one.more.startsWith(w) || one.more.includes(` ${w}`) ? 2 : 1;
      else return false;
      return true;
    });
    if (fits) found.push({ ...one, score });
  }
  // A group of that name brings all of its settings anyway.
  found.sort((a, b) => b.score - a.score);
  if (!found.length) return [h("h2", null, "Nothing found"), h("p", { class: "about" }, "Try fewer or other words: the name of a setting, a value, a key or a program.")];
  return [
    h("h2", null, found.length === 1 ? "1 setting" : `${found.length} settings`),
    h("div", { class: "card results" }, found.slice(0, MOST).map((f) => f.make())),
    found.length > MOST && h("p", { class: "about more" }, `The first ${MOST}. One more word narrows it down.`),
  ];
}

const FILES = "Files";

function filesPage() {
  const docs = Object.entries(all.docs).sort(([a], [b]) => (b === "cospace") - (a === "cospace"));
  const card = docs.flatMap(([id, doc]) =>
    doc.files.map((file, i) => {
      const what = { main: id === "cospace" ? "The config that comes with cospace" : "", own: "Your own settings, they win over the one above", theme: "Written by `cospace theme`", profiles: "Profiles, the last word" }[file.kind];
      return h("div", { class: "row" },
        h("div", null, h("div", { class: "name mono" }, file.path), what && h("div", { class: "about" }, prose(what)), file.error && h("div", { class: "error" }, file.error)),
        h("div", { class: "control" }, file.exists ? openButton(id, i) : h("span", { class: "unit" }, "not there yet")));
    }));
  return [h("h2", null, FILES), h("p", { class: "about" }, "Everything here is in these files. Changes on this page keep the comments in them; you can still edit them by hand."), h("br"), h("div", { class: "card" }, card)];
}

const openButton = (doc, file) =>
  h("button", { class: "button", type: "button", onclick: () => run(null, () => ask("/api/open", { doc, file })) }, "Open in the editor");

function banners() {
  const out = [];
  if (all.notice) out.push(h("div", { class: "banner info" }, h("div", null, all.notice)));
  for (const [id, doc] of Object.entries(all.docs)) {
    const broken = doc.files.findIndex((f) => f.error);
    if (!doc.problems.length && broken < 0) continue;
    const at = Math.max(broken, 0);
    const why = broken >= 0 ? [doc.files[at].error] : doc.problems.map((p) => p.replace(/^\w+\.toml: /, ""));
    out.push(h("div", { class: "banner", role: "alert" }, h("div", null, h("strong", null, `A mistake in ${id === "cospace" && broken < 0 ? "the config of cospace" : doc.files[at].path}. `), why.join(" ")), openButton(id, at)));
  }
  return out;
}

function navEl() {
  const go = (name) => (e) => {
    e.preventDefault();
    show(name);
  };
  const out = [];
  for (const name of sections()) {
    const on = !query && name === section;
    out.push(h("a", { href: "#", class: on ? "on" : "", "aria-current": on && "page", onclick: go(name) }, name));
    const groups = all.groups.filter((g) => g.section === name);
    if (on && groups.length > 1) {
      out.push(...groups.map((g) => h("a", { href: "#", class: "part", onclick: (e) => (e.preventDefault(), $(`g-${g.id}`)?.scrollIntoView({ behavior: "smooth" })) }, g.title)));
    }
  }
  out.push(h("hr"), h("a", { href: "#", class: !query && section === FILES ? "on" : "", onclick: go(FILES) }, FILES));
  return out;
}

function show(name) {
  section = name;
  query = $("search").value = "";
  draft = null;
  sessionStorage.setItem("section", name);
  render();
  $("page").scrollTop = 0;
}

/** Which control has the focus, to give it back after everything is new. */
function focused() {
  const el = document.activeElement;
  const place = el?.closest?.("[data-place], .draft");
  if (!place || el === place) return undefined;
  const find = (p) => [...p.querySelectorAll("input, select, textarea, button")];
  return { place: place.dataset.place, at: find(place).indexOf(el), add: Boolean(el.closest("[data-add]")), find };
}

function render() {
  if (!all) return;
  const page = $("page");
  const top = page.scrollTop;
  const focus = focused();
  words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!sections().includes(section) && section !== FILES) section = sections()[0];
  const main = words.length
    ? results()
    : section === FILES ? filesPage() : [h("h2", null, section), ...all.groups.filter((g) => g.section === section).map(groupEl)];
  $("nav").replaceChildren(...navEl());
  $("main").replaceChildren(...banners(), ...main.filter(Boolean));
  document.title = words.length ? `${query} · Settings` : `${section} · Settings`;
  page.scrollTop = top;
  if (!focus) return;
  const place = focus.place === undefined ? document.querySelector(".draft") : [...document.querySelectorAll("[data-place]")].find((p) => p.dataset.place === focus.place);
  if (!place) return;
  const el = focus.add ? place.querySelector("[data-add] input, [data-add] textarea") : focus.find(place)[focus.at];
  el?.focus({ preventScroll: true });
}

// ---- start

$("search").addEventListener("input", () => {
  query = $("search").value.trim();
  render();
  $("page").scrollTop = 0;
});

addEventListener("keydown", (e) => {
  const typing = e.target.closest?.("input:not([type=checkbox], [type=radio], [type=range]), textarea, select");
  if ((e.key === "/" && !typing) || (e.key === "f" && e.ctrlKey && !e.shiftKey && !e.altKey)) {
    e.preventDefault();
    $("search").focus();
    $("search").select();
  } else if (e.key === "Escape" && e.target === $("search") && query) {
    e.preventDefault();
    query = $("search").value = "";
    render();
  } else if (e.key === "z" && e.ctrlKey && !e.shiftKey && !typing) {
    e.preventDefault();
    undo();
  }
});

// Something else may have changed a file.
addEventListener("focus", () => {
  const typing = document.activeElement?.matches("main input, main textarea, main select");
  if (all && !typing && !draft) load().catch(() => {});
});

async function start() {
  const hash = new URLSearchParams(location.hash.slice(1));
  history.replaceState(null, "", "/");
  key = sessionStorage.getItem("key") ?? "";
  section = sessionStorage.getItem("section") ?? "";
  try {
    if (hash.get("c")) {
      key = (await ask("/api/start", { code: hash.get("c") })).key;
      sessionStorage.setItem("key", key);
    }
    query = $("search").value = hash.get("q") ?? "";
    await load();
    $("search").focus();
    setInterval(() => ask("/api/alive").catch(() => {}), 30_000);
  } catch (e) {
    if (e.status === 403) stopped();
    else if (e.status) toast(e.message, null, true);
    else throw e;
  }
}

start();
