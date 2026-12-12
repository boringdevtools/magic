import type { CellAddr } from './contract';

export interface Selection {
  anchor: CellAddr;
  focus: CellAddr;
}

export interface KeyInput {
  key: string;
  shift: boolean;
  /** Ctrl or Cmd. */
  mod: boolean;
}

export interface Bounds {
  /** Grid extent (exclusive). */
  rows: number;
  cols: number;
  /** Used range (exclusive), for Ctrl+End / Ctrl+A. */
  used: { rows: number; cols: number };
  isEmpty(a: CellAddr): boolean;
}

export const single = (a: CellAddr): Selection => ({ anchor: a, focus: a });

export function rectOf(sel: Selection): { r0: number; r1: number; c0: number; c1: number } {
  return {
    r0: Math.min(sel.anchor.row, sel.focus.row),
    r1: Math.max(sel.anchor.row, sel.focus.row),
    c0: Math.min(sel.anchor.col, sel.focus.col),
    c1: Math.max(sel.anchor.col, sel.focus.col),
  };
}

type Dir = readonly [dr: number, dc: number];
const DIRS: Record<string, Dir> = {
  ArrowUp: [-1, 0],
  ArrowDown: [1, 0],
  ArrowLeft: [0, -1],
  ArrowRight: [0, 1],
};

function step(p: CellAddr, d: Dir, b: Bounds): CellAddr | null {
  const row = p.row + d[0];
  const col = p.col + d[1];
  if (row < 0 || col < 0 || row >= b.rows || col >= b.cols) return null;
  return { row, col };
}

/** Sheets-style Ctrl+arrow: edge of the current data block, else the next data cell, else the grid edge. */
function jump(p: CellAddr, d: Dir, b: Bounds): CellAddr {
  const next = step(p, d, b);
  if (!next) return p;
  let cur = p;
  if (!b.isEmpty(p) && !b.isEmpty(next)) {
    for (let n = step(cur, d, b); n && !b.isEmpty(n); n = step(cur, d, b)) cur = n;
    return cur;
  }
  cur = next;
  while (b.isEmpty(cur)) {
    const n = step(cur, d, b);
    if (!n) return cur;
    cur = n;
  }
  return cur;
}

const lastUsed = (b: Bounds): CellAddr => ({
  row: Math.max(0, b.used.rows - 1),
  col: Math.max(0, b.used.cols - 1),
});

export function reduceKey(sel: Selection, k: KeyInput, b: Bounds): Selection {
  const extend = (to: CellAddr): Selection =>
    k.shift ? { anchor: sel.anchor, focus: to } : single(to);
  const dir = DIRS[k.key];
  if (dir) return extend(k.mod ? jump(sel.focus, dir, b) : (step(sel.focus, dir, b) ?? sel.focus));
  switch (k.key) {
    case 'Tab': {
      const t = step(sel.focus, k.shift ? [0, -1] : [0, 1], b);
      return single(t ?? sel.focus);
    }
    case 'Enter': {
      const t = step(sel.focus, k.shift ? [-1, 0] : [1, 0], b);
      return single(t ?? sel.focus);
    }
    case 'Home':
      return extend(k.mod ? { row: 0, col: 0 } : { row: sel.focus.row, col: 0 });
    case 'End':
      return extend(
        k.mod ? lastUsed(b) : { row: sel.focus.row, col: Math.max(0, b.used.cols - 1) },
      );
    case 'a':
    case 'A':
      return k.mod ? { anchor: { row: 0, col: 0 }, focus: lastUsed(b) } : sel;
    default:
      return sel;
  }
}
