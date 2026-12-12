import { describe, expect, it } from 'vitest';
import { cellKey } from './addr.js';
import { DepGraph } from './graph.js';

const k = (row: number, col: number) => cellKey({ row, col });

describe('DepGraph', () => {
  it('orders a chain', () => {
    const g = new DepGraph();
    g.setDeps(k(1, 0), [{ row: 0, col: 0 }]);
    g.setDeps(k(2, 0), [{ row: 1, col: 0 }]);
    expect(g.dependentsOf([k(0, 0)])).toEqual([k(0, 0), k(1, 0), k(2, 0)]);
  });
  it('visits a diamond node once, after both parents', () => {
    const g = new DepGraph();
    g.setDeps(k(0, 1), [{ row: 0, col: 0 }]);
    g.setDeps(k(0, 2), [{ row: 0, col: 0 }]);
    g.setDeps(k(0, 3), [
      { row: 0, col: 1 },
      { row: 0, col: 2 },
    ]);
    const order = g.dependentsOf([k(0, 0)]);
    expect(order.filter((n) => n === k(0, 3))).toHaveLength(1);
    expect(order.indexOf(k(0, 3))).toBe(3);
  });
  it('range deps hit when a covered cell changes, incl. whole columns', () => {
    const g = new DepGraph();
    g.setDeps(k(0, 1), [
      { from: { row: 0, col: 0 }, to: { row: 1048575, col: 0 }, wholeCol: true },
    ]);
    g.setDeps(k(1, 1), [{ from: { row: 0, col: 0 }, to: { row: 4, col: 0 } }]);
    expect(g.dependentsOf([k(499, 0)])).toContain(k(0, 1));
    expect(g.dependentsOf([k(499, 0)])).not.toContain(k(1, 1));
    expect(g.dependentsOf([k(2, 0)])).toContain(k(1, 1));
  });
  it('detects cycles and recovers when deps change', () => {
    const g = new DepGraph();
    g.setDeps(k(0, 0), [{ row: 0, col: 1 }]);
    g.setDeps(k(0, 1), [{ row: 0, col: 0 }]);
    g.dependentsOf([k(0, 0)]);
    expect(g.cyclic(k(0, 0))).toBe(true);
    expect(g.cyclic(k(0, 1))).toBe(true);
    g.setDeps(k(0, 0), []);
    g.dependentsOf([k(0, 0)]);
    expect(g.cyclic(k(0, 1))).toBe(false);
  });
  it('flags self references', () => {
    const g = new DepGraph();
    g.setDeps(k(0, 0), [{ row: 0, col: 0 }]);
    g.dependentsOf([k(0, 0)]);
    expect(g.cyclic(k(0, 0))).toBe(true);
  });
});
