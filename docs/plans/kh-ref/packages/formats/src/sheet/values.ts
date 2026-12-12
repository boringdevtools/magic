import type { CellValue, SheetErrorCode } from './types.js';

export const EMPTY: CellValue = { kind: 'empty' };
export const num = (value: number): CellValue => ({ kind: 'number', value });
export const str = (value: string): CellValue => ({ kind: 'string', value });
export const bool = (value: boolean): CellValue => ({ kind: 'boolean', value });
export const err = (value: SheetErrorCode): CellValue => ({ kind: 'error', value });

const NUMERIC = /^\s*[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?\s*$/i;
const ISO_DATE = /^(\d{4})-(\d{2})-(\d{2})$/;

/** Days since 1899-12-30 (Sheets/Excel serial), or null for an impossible calendar date. */
export const dateToSerial = (y: number, m: number, d: number): number | null => {
  const t = Date.UTC(y, m - 1, d);
  const dt = new Date(t);
  if (dt.getUTCFullYear() !== y || dt.getUTCMonth() !== m - 1 || dt.getUTCDate() !== d) return null;
  return Math.round(t / 86_400_000) + 25_569;
};

export const serialToDate = (serial: number): { y: number; m: number; d: number } => {
  const dt = new Date((Math.floor(serial) - 25_569) * 86_400_000);
  return { y: dt.getUTCFullYear(), m: dt.getUTCMonth() + 1, d: dt.getUTCDate() };
};

export const toNumber = (v: CellValue): number | SheetErrorCode => {
  switch (v.kind) {
    case 'empty':
      return 0;
    case 'number':
      return v.value;
    case 'boolean':
      return v.value ? 1 : 0;
    case 'error':
      return v.value;
    case 'string':
      return NUMERIC.test(v.value) ? Number(v.value) : '#VALUE!';
  }
};

export const formatNumber = (n: number): string => {
  if (Number.isInteger(n)) return String(n);
  return String(Number(n.toPrecision(15)));
};

export const toText = (v: CellValue): string => {
  switch (v.kind) {
    case 'empty':
      return '';
    case 'number':
      return formatNumber(v.value);
    case 'string':
      return v.value;
    case 'boolean':
      return v.value ? 'TRUE' : 'FALSE';
    case 'error':
      return v.value;
  }
};

export const toBool = (v: CellValue): boolean | SheetErrorCode => {
  switch (v.kind) {
    case 'empty':
      return false;
    case 'boolean':
      return v.value;
    case 'number':
      return v.value !== 0;
    case 'error':
      return v.value;
    case 'string': {
      const u = v.value.toUpperCase();
      return u === 'TRUE' ? true : u === 'FALSE' ? false : '#VALUE!';
    }
  }
};

const rank = (v: CellValue): number =>
  v.kind === 'number' || v.kind === 'empty' ? 0 : v.kind === 'string' ? 1 : 2;

/** Sheets ordering: numbers < text < booleans; text compares case-insensitively. */
export const compareValues = (a: CellValue, b: CellValue): -1 | 0 | 1 => {
  const ra = rank(a);
  const rb = rank(b);
  if (ra !== rb) return ra < rb ? -1 : 1;
  let x: number | string | boolean;
  let y: number | string | boolean;
  if (ra === 0) {
    x = a.kind === 'number' ? a.value : 0;
    y = b.kind === 'number' ? b.value : 0;
  } else if (ra === 1) {
    x = toText(a).toLowerCase();
    y = toText(b).toLowerCase();
  } else {
    x = a.kind === 'boolean' && a.value;
    y = b.kind === 'boolean' && b.value;
  }
  return x < y ? -1 : x > y ? 1 : 0;
};

/** Canonical (file) input → value. Formulas are handled by the model, not here. */
export const parseLiteral = (input: string): CellValue => {
  if (input === '') return EMPTY;
  if (input.startsWith("'=")) return str(input.slice(1));
  if (NUMERIC.test(input)) return num(Number(input));
  const u = input.toUpperCase();
  if (u === 'TRUE') return bool(true);
  if (u === 'FALSE') return bool(false);
  const m = ISO_DATE.exec(input);
  if (m) {
    const serial = dateToSerial(Number(m[1]), Number(m[2]), Number(m[3]));
    if (serial !== null) return num(serial);
  }
  return str(input);
};
