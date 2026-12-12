import type { CellFormat, ColumnFormat, ColumnMeta, SheetMeta } from './types.js';

const FORMATS: readonly ColumnFormat[] = [
  'number',
  'integer',
  'currency',
  'percent',
  'date',
  'text',
];
const COL_KEY = /^[A-Z]{1,3}$/;
const CELL_KEY = /^[A-Z]{1,3}[1-9]\d{0,6}$/;

const isRecord = (x: unknown): x is Record<string, unknown> =>
  typeof x === 'object' && x !== null && !Array.isArray(x);

export const defaultMeta = (): SheetMeta => ({ version: 1, columns: {} });

const parseColumn = (raw: unknown): ColumnMeta | null => {
  if (!isRecord(raw)) return null;
  const out: ColumnMeta = {};
  if (typeof raw.width === 'number' && raw.width > 0) out.width = raw.width;
  if (FORMATS.includes(raw.format as ColumnFormat)) out.format = raw.format as ColumnFormat;
  if (typeof raw.currency === 'string') out.currency = raw.currency;
  return Object.keys(out).length ? out : null;
};

const parseCell = (raw: unknown): CellFormat | null => {
  if (!isRecord(raw) || !FORMATS.includes(raw.format as ColumnFormat)) return null;
  const out: CellFormat = { format: raw.format as ColumnFormat };
  if (typeof raw.currency === 'string') out.currency = raw.currency;
  return out;
};

/** Invalid input yields defaults; unknown top-level keys are kept in `extra`. */
export const parseSheetMeta = (json: string | null): SheetMeta => {
  if (!json) return defaultMeta();
  let raw: unknown;
  try {
    raw = JSON.parse(json);
  } catch {
    return defaultMeta();
  }
  if (!isRecord(raw)) return defaultMeta();
  const meta = defaultMeta();
  if (isRecord(raw.columns)) {
    for (const [k, v] of Object.entries(raw.columns)) {
      const col = COL_KEY.test(k) ? parseColumn(v) : null;
      if (col) meta.columns[k] = col;
    }
  }
  if (isRecord(raw.cells)) {
    const cells: Record<string, CellFormat> = {};
    for (const [k, v] of Object.entries(raw.cells)) {
      const cell = CELL_KEY.test(k) ? parseCell(v) : null;
      if (cell) cells[k] = cell;
    }
    if (Object.keys(cells).length) meta.cells = cells;
  }
  if (isRecord(raw.freeze)) {
    const freeze: { rows?: number; cols?: number } = {};
    if (typeof raw.freeze.rows === 'number' && raw.freeze.rows > 0) freeze.rows = raw.freeze.rows;
    if (typeof raw.freeze.cols === 'number' && raw.freeze.cols > 0) freeze.cols = raw.freeze.cols;
    if (freeze.rows || freeze.cols) meta.freeze = freeze;
  }
  const extra: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(raw)) {
    if (k !== 'version' && k !== 'columns' && k !== 'cells' && k !== 'freeze') extra[k] = v;
  }
  if (Object.keys(extra).length) meta.extra = extra;
  return meta;
};

/** `null` when everything is default, so no sidecar is written. */
export const serializeSheetMeta = (m: SheetMeta): string | null => {
  const columns = Object.fromEntries(
    Object.entries(m.columns).filter(([, c]) => c && Object.keys(c).length > 0),
  );
  const cells = Object.fromEntries(
    Object.entries(m.cells ?? {}).filter(([, c]) => c && Object.keys(c).length > 0),
  );
  const hasCells = Object.keys(cells).length > 0;
  const hasFreeze = !!(m.freeze?.rows || m.freeze?.cols);
  const hasExtra = !!m.extra && Object.keys(m.extra).length > 0;
  if (Object.keys(columns).length === 0 && !hasCells && !hasFreeze && !hasExtra) return null;
  const out: Record<string, unknown> = { version: 1, columns };
  if (hasCells) out.cells = cells;
  if (hasFreeze) out.freeze = m.freeze;
  if (hasExtra) Object.assign(out, m.extra);
  return `${JSON.stringify(out, null, 2)}\n`;
};
