import type { CellValue } from './types.js';

/** One sheet row. `raw` is the original line text, kept until the row is edited so unchanged rows re-emit byte for byte. */
export interface RowRec {
  cells: string[];
  raw: string | null;
  /** Original line ending ('' for a final line without one). */
  eol: string;
  /** Lazily parsed literal values, by column; dropped whenever cells move or change. */
  vals?: (CellValue | undefined)[];
}

export interface CsvDoc {
  rows: RowRec[];
  trailingNewline: boolean;
  /** Most common line ending; used for rows that have none of their own. */
  eol: string;
}

const COMMA = 44;
const LF = 10;
const CR = 13;
const QUOTE = 34;

export const parseCsvDoc = (text: string): CsvDoc => {
  const rows: RowRec[] = [];
  const n = text.length;
  const counts: Record<string, number> = { '\n': 0, '\r\n': 0, '\r': 0 };
  let i = 0;
  let rowStart = 0;
  let cells: string[] = [];
  const endRow = (end: number, eol: string): void => {
    if (cells.length === 1 && cells[0] === '') cells = [];
    rows.push({ cells, raw: text.slice(rowStart, end), eol });
    if (eol) counts[eol] = (counts[eol] as number) + 1;
    cells = [];
    rowStart = end + eol.length;
  };
  while (i < n) {
    let field: string;
    if (text.charCodeAt(i) === QUOTE) {
      i++;
      let buf = '';
      for (;;) {
        const j = text.indexOf('"', i);
        if (j < 0) {
          buf += text.slice(i);
          i = n;
          break;
        }
        buf += text.slice(i, j);
        if (text.charCodeAt(j + 1) === QUOTE) {
          buf += '"';
          i = j + 2;
        } else {
          i = j + 1;
          break;
        }
      }
      let k = i;
      while (k < n) {
        const c = text.charCodeAt(k);
        if (c === COMMA || c === LF || c === CR) break;
        k++;
      }
      field = buf + text.slice(i, k);
      i = k;
    } else {
      let k = i;
      while (k < n) {
        const c = text.charCodeAt(k);
        if (c === COMMA || c === LF || c === CR) break;
        k++;
      }
      field = text.slice(i, k);
      i = k;
    }
    cells.push(field);
    if (i >= n) {
      endRow(n, '');
      break;
    }
    const c = text.charCodeAt(i);
    if (c === COMMA) {
      i++;
      if (i >= n) {
        cells.push('');
        endRow(n, '');
      }
      continue;
    }
    const eol = c === CR && text.charCodeAt(i + 1) === LF ? '\r\n' : c === CR ? '\r' : '\n';
    endRow(i, eol);
    i += eol.length;
  }
  const dominant = (['\r\n', '\n', '\r'] as const).reduce(
    (a, b) => ((counts[b] as number) > (counts[a] as number) ? b : a),
    '\n',
  );
  const last = rows[rows.length - 1];
  return { rows, trailingNewline: last ? last.eol !== '' : true, eol: dominant };
};

const needsQuote = /[",\r\n]/;

const serializeRow = (cells: readonly string[]): string => {
  let end = cells.length;
  while (end > 0 && cells[end - 1] === '') end--;
  let out = '';
  for (let i = 0; i < end; i++) {
    const c = cells[i] as string;
    if (i > 0) out += ',';
    out += needsQuote.test(c) ? `"${c.replace(/"/g, '""')}"` : c;
  }
  return out;
};

export const hasContent = (r: RowRec): boolean => r.cells.some((c) => c !== '');

export const emitCsv = (
  rows: readonly RowRec[],
  trailingNewline: boolean,
  dominant: string,
): string => {
  let n = rows.length;
  while (n > 0) {
    const r = rows[n - 1] as RowRec;
    if (r.raw !== null || hasContent(r)) break;
    n--;
  }
  let out = '';
  for (let i = 0; i < n; i++) {
    const r = rows[i] as RowRec;
    out += r.raw ?? serializeRow(r.cells);
    out += i < n - 1 || trailingNewline ? r.eol || dominant : '';
  }
  return out;
};
