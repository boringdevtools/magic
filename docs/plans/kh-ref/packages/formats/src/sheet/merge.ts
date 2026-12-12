import type { StructuralMergeResult } from '../merge.js';
import { emitCsv, parseCsvDoc } from './csv-io.js';
import { parseSheetMeta, serializeSheetMeta } from './meta.js';
import type { CellFormat, ColumnMeta, SheetMeta } from './types.js';

const dims = (grid: readonly (readonly string[])[]): { rows: number; cols: number } => {
  let rows = 0;
  let cols = 0;
  for (let r = 0; r < grid.length; r++) {
    const row = grid[r] as readonly string[];
    let last = row.length - 1;
    while (last >= 0 && row[last] === '') last--;
    if (last >= 0) {
      rows = r + 1;
      if (last + 1 > cols) cols = last + 1;
    }
  }
  return { rows, cols };
};

/**
 * Cell-wise three-way merge. Different cells merge; the same cell changed differently is a
 * conflict. Any change in row or column count (inserted/deleted rows or columns) returns null
 * so the line-based diff3 fallback decides — a positional merge would pair up shifted rows.
 */
export const mergeSheetCsv = (
  base: string,
  local: string,
  remote: string,
): StructuralMergeResult | null => {
  if (local === remote || remote === base) return { clean: true, content: local };
  if (local === base) return { clean: true, content: remote };
  // One parser for all three: the legacy one treats a mid-field quote as a quote start, which
  // would misalign the compared grids with the rows of `doc` below.
  const grid = (text: string): string[][] => parseCsvDoc(text).rows.map((row) => row.cells);
  const b = grid(base);
  const l = grid(local);
  const r = grid(remote);
  const db = dims(b);
  const dl = dims(l);
  const dr = dims(r);
  if (dl.rows !== db.rows || dl.cols !== db.cols || dr.rows !== db.rows || dr.cols !== db.cols) {
    return null;
  }
  const doc = parseCsvDoc(local);
  for (let y = 0; y < db.rows; y++) {
    for (let x = 0; x < db.cols; x++) {
      const cb = b[y]?.[x] ?? '';
      const cl = l[y]?.[x] ?? '';
      const cr = r[y]?.[x] ?? '';
      if (cl === cr || cr === cb) continue;
      if (cl !== cb) return { clean: false };
      const row = doc.rows[y];
      if (!row) return null;
      while (row.cells.length <= x) row.cells.push('');
      row.cells[x] = cr;
      row.raw = null;
    }
  }
  return { clean: true, content: emitCsv(doc.rows, doc.trailingNewline, doc.eol) };
};

const DEFAULT_JSON = '{\n  "version": 1,\n  "columns": {}\n}\n';

const valid = (s: string): boolean => {
  try {
    JSON.parse(s);
    return true;
  } catch {
    return false;
  }
};

type Merged<T> = { ok: true; value: T | undefined } | { ok: false };

const merge3 = <T>(b: T | undefined, l: T | undefined, r: T | undefined): Merged<T> => {
  const eq = (x: T | undefined, y: T | undefined) => JSON.stringify(x) === JSON.stringify(y);
  if (eq(l, r) || eq(r, b)) return { ok: true, value: l };
  if (eq(l, b)) return { ok: true, value: r };
  return { ok: false };
};

/** Key-level three-way merge of the sidecar: per column field, per freeze field, per unknown key. */
export const mergeSheetMeta = (
  base: string,
  local: string,
  remote: string,
): StructuralMergeResult | null => {
  if (![base, local, remote].every((s) => s === '' || valid(s))) return null;
  const b = parseSheetMeta(base || null);
  const l = parseSheetMeta(local || null);
  const r = parseSheetMeta(remote || null);
  const out: SheetMeta = { version: 1, columns: {} };

  const keys = new Set([
    ...Object.keys(b.columns),
    ...Object.keys(l.columns),
    ...Object.keys(r.columns),
  ]);
  for (const k of keys) {
    const merged: ColumnMeta = {};
    for (const f of ['width', 'format', 'currency'] as const) {
      const m = merge3(b.columns[k]?.[f], l.columns[k]?.[f], r.columns[k]?.[f]);
      if (!m.ok) return { clean: false };
      if (m.value !== undefined) Object.assign(merged, { [f]: m.value });
    }
    if (Object.keys(merged).length) out.columns[k] = merged;
  }

  const cellKeys = new Set([
    ...Object.keys(b.cells ?? {}),
    ...Object.keys(l.cells ?? {}),
    ...Object.keys(r.cells ?? {}),
  ]);
  const cells: Record<string, CellFormat> = {};
  for (const k of cellKeys) {
    const merged: CellFormat = {};
    for (const f of ['format', 'currency'] as const) {
      const m = merge3(b.cells?.[k]?.[f], l.cells?.[k]?.[f], r.cells?.[k]?.[f]);
      if (!m.ok) return { clean: false };
      if (m.value !== undefined) Object.assign(merged, { [f]: m.value });
    }
    if (Object.keys(merged).length) cells[k] = merged;
  }
  if (Object.keys(cells).length) out.cells = cells;

  const freeze: { rows?: number; cols?: number } = {};
  for (const f of ['rows', 'cols'] as const) {
    const m = merge3(b.freeze?.[f], l.freeze?.[f], r.freeze?.[f]);
    if (!m.ok) return { clean: false };
    if (m.value) freeze[f] = m.value;
  }
  if (freeze.rows || freeze.cols) out.freeze = freeze;

  const extra: Record<string, unknown> = {};
  const extraKeys = new Set([
    ...Object.keys(b.extra ?? {}),
    ...Object.keys(l.extra ?? {}),
    ...Object.keys(r.extra ?? {}),
  ]);
  for (const k of extraKeys) {
    const m = merge3(b.extra?.[k], l.extra?.[k], r.extra?.[k]);
    if (!m.ok) return { clean: false };
    if (m.value !== undefined) extra[k] = m.value;
  }
  if (Object.keys(extra).length) out.extra = extra;

  return { clean: true, content: serializeSheetMeta(out) ?? DEFAULT_JSON };
};
