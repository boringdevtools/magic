/** Mail → kaihuman deep link: `/quick-todo#text=&url=&due=&stream=`. Any site can craft it, so
 * everything here is validated and the page only prefills (never saves). */
export const MAX_TEXT = 500;

export type QuickTodoLink = { text: string; url: string; due: string; stream: string };

const decode = (v: string): string => {
  try {
    return decodeURIComponent(v);
  } catch {
    return '';
  }
};

const validDue = (v: string): boolean => {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(v)) return false;
  const d = new Date(`${v}T00:00:00Z`);
  return !Number.isNaN(d.getTime()) && d.toISOString().startsWith(v);
};

const httpUrl = (v: string): string => {
  try {
    const u = new URL(v);
    return u.protocol === 'http:' || u.protocol === 'https:' ? v : '';
  } catch {
    return '';
  }
};

export const parseQuickTodoFragment = (hash: string): QuickTodoLink => {
  const raw: Record<string, string> = {};
  for (const part of hash.replace(/^#/, '').split('&')) {
    const i = part.indexOf('=');
    if (i > 0) raw[part.slice(0, i)] = decode(part.slice(i + 1).replace(/\+/g, '%20'));
  }
  const due = (raw.due ?? '').trim();
  return {
    text: (raw.text ?? '').trim().slice(0, MAX_TEXT),
    url: httpUrl((raw.url ?? '').trim()),
    due: validDue(due) ? due : '',
    stream: (raw.stream ?? '').trim(),
  };
};

/** `stream` is a todo file path or a name (file name minus `.todos.md`); unknown → inbox. */
export const resolveStream = (stream: string, todoPaths: string[], inboxPath: string): string => {
  if (!stream) return inboxPath;
  const wanted = stream.toLowerCase();
  const byPath = todoPaths.find((p) => p.toLowerCase() === wanted);
  if (byPath) return byPath;
  const byName = todoPaths.find(
    (p) => (p.split('/').pop() ?? '').toLowerCase() === `${wanted}.todos.md`,
  );
  return byName ?? inboxPath;
};

/** Keeps the link back to the mail as a Markdown link in the todo text. */
export const todoTextWithLink = (text: string, url: string): string => {
  if (!url) return text;
  const label = text.replace(/[[\]]/g, '\\$&');
  const href = url.replace(/\(/g, '%28').replace(/\)/g, '%29');
  return `[${label}](${href})`;
};
