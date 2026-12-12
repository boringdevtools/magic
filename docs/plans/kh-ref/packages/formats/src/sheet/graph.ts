import { cellKey, MAX_COLS, type RangeRef } from './addr.js';
import type { CellAddr } from './types.js';

interface RangeEntry {
  readonly r0: number;
  readonly r1: number;
  readonly dependent: number;
}

const isRange = (r: CellAddr | RangeRef): r is RangeRef => 'from' in r;

/**
 * Dependency graph keyed by `row * 16384 + col`. A range is one entry per column it spans (with
 * its row interval), not one edge per covered cell, so `SUM(A:A)` stays cheap.
 */
export class DepGraph {
  /** precedent cell → dependents */
  private readonly points = new Map<number, Set<number>>();
  /** column → range entries covering it */
  private readonly columns = new Map<number, Set<RangeEntry>>();
  /** dependent → what it registered, for removal */
  private readonly owned = new Map<
    number,
    { points: number[]; ranges: Array<[number, RangeEntry]> }
  >();
  private cycleSet = new Set<number>();

  setDeps(cell: number, refs: ReadonlyArray<CellAddr | RangeRef>): void {
    this.clear(cell);
    if (refs.length === 0) return;
    const mine: { points: number[]; ranges: Array<[number, RangeEntry]> } = {
      points: [],
      ranges: [],
    };
    for (const ref of refs) {
      if (isRange(ref)) {
        const entry: RangeEntry = { r0: ref.from.row, r1: ref.to.row, dependent: cell };
        for (let c = ref.from.col; c <= ref.to.col; c++) {
          let set = this.columns.get(c);
          if (!set) {
            set = new Set();
            this.columns.set(c, set);
          }
          set.add(entry);
          mine.ranges.push([c, entry]);
        }
      } else {
        const k = cellKey(ref);
        let set = this.points.get(k);
        if (!set) {
          set = new Set();
          this.points.set(k, set);
        }
        set.add(cell);
        mine.points.push(k);
      }
    }
    this.owned.set(cell, mine);
  }

  clear(cell: number): void {
    const mine = this.owned.get(cell);
    if (!mine) return;
    for (const k of mine.points) {
      const set = this.points.get(k);
      set?.delete(cell);
      if (set && set.size === 0) this.points.delete(k);
    }
    for (const [c, entry] of mine.ranges) {
      const set = this.columns.get(c);
      set?.delete(entry);
      if (set && set.size === 0) this.columns.delete(c);
    }
    this.owned.delete(cell);
  }

  private direct(node: number, into: Set<number>): void {
    const p = this.points.get(node);
    if (p) for (const d of p) into.add(d);
    const col = node % MAX_COLS;
    const row = (node - col) / MAX_COLS;
    const ranges = this.columns.get(col);
    if (ranges) for (const e of ranges) if (e.r0 <= row && row <= e.r1) into.add(e.dependent);
  }

  /**
   * The affected set — `cells` plus everything that transitively depends on them — in
   * dependency order. Members of a cycle (and what only hangs off a cycle) come last and are
   * reported by `cyclic` until the next call.
   */
  dependentsOf(cells: readonly number[]): number[] {
    const adj = new Map<number, number[]>();
    const queue: number[] = [];
    for (const c of cells) {
      if (!adj.has(c)) {
        adj.set(c, []);
        queue.push(c);
      }
    }
    const scratch = new Set<number>();
    for (let i = 0; i < queue.length; i++) {
      const n = queue[i] as number;
      scratch.clear();
      this.direct(n, scratch);
      const out = [...scratch];
      adj.set(n, out);
      for (const d of out) {
        if (!adj.has(d)) {
          adj.set(d, []);
          queue.push(d);
        }
      }
    }
    const indeg = new Map<number, number>();
    for (const n of adj.keys()) indeg.set(n, 0);
    for (const outs of adj.values())
      for (const d of outs) indeg.set(d, (indeg.get(d) as number) + 1);
    const order: number[] = [];
    const ready: number[] = [];
    for (const [n, d] of indeg) if (d === 0) ready.push(n);
    for (let i = 0; i < ready.length; i++) {
      const n = ready[i] as number;
      order.push(n);
      for (const d of adj.get(n) as number[]) {
        const left = (indeg.get(d) as number) - 1;
        indeg.set(d, left);
        if (left === 0) ready.push(d);
      }
    }
    this.cycleSet = new Set();
    if (order.length < adj.size) {
      for (const [n, d] of indeg) {
        if (d > 0) {
          this.cycleSet.add(n);
          order.push(n);
        }
      }
    }
    return order;
  }

  /** Whether `cell` was in (or only reachable through) a cycle in the last `dependentsOf`. */
  cyclic(cell: number): boolean {
    return this.cycleSet.has(cell);
  }

  /** Direct precedents' dependents lookup, for tests and the model's cycle guard. */
  dependentsDirect(cell: number): number[] {
    const s = new Set<number>();
    this.direct(cell, s);
    return [...s];
  }
}
