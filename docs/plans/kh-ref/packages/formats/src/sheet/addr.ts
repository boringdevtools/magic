import type { CellAddr } from './types.js';

export interface RangeRef {
  readonly from: CellAddr;
  readonly to: CellAddr;
  /** `B:B` style reference: rows are unbounded and clamp to the used range at evaluation. */
  readonly wholeCol?: boolean;
}

export const MAX_COLS = 16384;
export const MAX_ROWS = 1_048_576;

export const colToLetters = (col: number): string => {
  let n = col + 1;
  let s = '';
  while (n > 0) {
    const r = (n - 1) % 26;
    s = String.fromCharCode(65 + r) + s;
    n = Math.floor((n - 1) / 26);
  }
  return s;
};

export const lettersToCol = (letters: string): number => {
  let n = 0;
  for (let i = 0; i < letters.length; i++) n = n * 26 + (letters.toUpperCase().charCodeAt(i) - 64);
  return n - 1;
};

const A1 = /^\$?([A-Za-z]{1,3})\$?(\d{1,7})$/;

export const parseA1 = (s: string): CellAddr | null => {
  const m = A1.exec(s);
  if (!m) return null;
  const col = lettersToCol(m[1] as string);
  const row = Number(m[2]) - 1;
  if (row < 0 || row >= MAX_ROWS || col >= MAX_COLS) return null;
  return { row, col };
};

export const toA1 = (a: CellAddr): string => `${colToLetters(a.col)}${a.row + 1}`;

/** Packed key used by the dependency graph. */
export const cellKey = (a: CellAddr): number => a.row * MAX_COLS + a.col;
export const keyToAddr = (k: number): CellAddr => ({
  row: Math.floor(k / MAX_COLS),
  col: k % MAX_COLS,
});
