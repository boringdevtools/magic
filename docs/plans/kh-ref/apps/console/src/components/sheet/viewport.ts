export const ROW_H = 24;
export const HEADER_H = 24;
export const ROW_HEADER_W = 48;
export const DEFAULT_COL_W = 100;
export const MIN_COL_W = 40;

export function colLetters(col: number): string {
  let s = '';
  let n = col;
  while (n >= 0) {
    s = String.fromCharCode(65 + (n % 26)) + s;
    n = Math.floor(n / 26) - 1;
  }
  return s;
}

/** Cumulative left edges: offsets[i] = left of column i, offsets[n] = total width. */
export function colOffsets(widths: readonly number[]): number[] {
  const out = new Array<number>(widths.length + 1);
  out[0] = 0;
  for (let i = 0; i < widths.length; i++) out[i + 1] = (out[i] as number) + (widths[i] as number);
  return out;
}

/** Largest column index whose left edge is <= x (clamped to the column range). */
export function findCol(offsets: readonly number[], x: number): number {
  let lo = 0;
  let hi = offsets.length - 2;
  if (hi < 0) return 0;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if ((offsets[mid] as number) <= x) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

export interface Range {
  r0: number;
  /** Exclusive. */
  r1: number;
  c0: number;
  /** Exclusive. */
  c1: number;
}

export function visibleRange(
  scrollTop: number,
  scrollLeft: number,
  viewportH: number,
  viewportW: number,
  rowH: number,
  colWidths: readonly number[],
  overscan = 4,
): Range {
  const offsets = colOffsets(colWidths);
  const n = colWidths.length;
  return {
    r0: Math.max(0, Math.floor(scrollTop / rowH) - overscan),
    r1: Math.ceil((scrollTop + viewportH) / rowH) + overscan,
    c0: Math.max(0, findCol(offsets, scrollLeft) - overscan),
    c1: Math.min(n, findCol(offsets, scrollLeft + viewportW) + 1 + overscan),
  };
}

export function sameRange(a: Range | null, b: Range): boolean {
  return !!a && a.r0 === b.r0 && a.r1 === b.r1 && a.c0 === b.c0 && a.c1 === b.c1;
}

export const AUTOSCROLL_MAX = 40;

/**
 * Pixels to scroll per tick while drag-selecting: 0 while the pointer is inside [start, end],
 * otherwise proportional to how far outside it is (min 4, capped), signed toward the pointer.
 */
export function autoScrollDelta(pointer: number, start: number, end: number): number {
  const over = pointer < start ? pointer - start : pointer > end ? pointer - end : 0;
  if (over === 0) return 0;
  const mag = Math.min(AUTOSCROLL_MAX, 4 + Math.abs(over) / 4);
  return over < 0 ? -mag : mag;
}
