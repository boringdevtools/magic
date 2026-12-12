import { describe, expect, it } from 'vitest';
import type { CellAddr } from './contract';
import { type Bounds, type KeyInput, reduceKey, type Selection, single } from './selection';

const mk = (data: string[]): Bounds => {
  const set = new Set(data);
  return {
    rows: 10,
    cols: 10,
    used: { rows: 5, cols: 3 },
    isEmpty: (a: CellAddr) => !set.has(`${a.row}:${a.col}`),
  };
};
const key = (k: string, o: Partial<KeyInput> = {}): KeyInput => ({
  key: k,
  shift: false,
  mod: false,
  ...o,
});
const at = (row: number, col: number): Selection => single({ row, col });
const empty = mk([]);

describe('reduceKey', () => {
  it.each([
    ['ArrowDown', {}, at(1, 0)],
    ['ArrowRight', {}, at(0, 1)],
    ['Tab', {}, at(0, 1)],
    ['Enter', {}, at(1, 0)],
    ['Home', { mod: true }, at(0, 0)],
    ['End', { mod: true }, at(4, 2)],
  ] as const)('%s from A1', (k, o, want) => {
    expect(reduceKey(at(0, 0), key(k, o), empty)).toEqual(want);
  });

  it('clamps at the edges', () => {
    expect(reduceKey(at(0, 0), key('ArrowUp'), empty)).toEqual(at(0, 0));
    expect(reduceKey(at(9, 9), key('ArrowDown'), empty)).toEqual(at(9, 9));
  });

  it('reverses with shift for Tab/Enter', () => {
    expect(reduceKey(at(2, 2), key('Tab', { shift: true }), empty)).toEqual(at(2, 1));
    expect(reduceKey(at(2, 2), key('Enter', { shift: true }), empty)).toEqual(at(1, 2));
  });

  it('extends with shift+arrow keeping the anchor', () => {
    const s = reduceKey(
      reduceKey(at(1, 1), key('ArrowDown', { shift: true }), empty),
      key('ArrowRight', { shift: true }),
      empty,
    );
    expect(s).toEqual({ anchor: { row: 1, col: 1 }, focus: { row: 2, col: 2 } });
  });

  it('Ctrl+A selects the used range', () => {
    expect(reduceKey(at(3, 3), key('a', { mod: true }), empty)).toEqual({
      anchor: { row: 0, col: 0 },
      focus: { row: 4, col: 2 },
    });
  });

  describe('Ctrl+arrow jumps', () => {
    const b = mk(['0:0', '1:0', '2:0', '5:0', '6:0']);
    it('to the end of a data block', () =>
      expect(reduceKey(at(0, 0), key('ArrowDown', { mod: true }), b)).toEqual(at(2, 0)));
    it('across a gap to the next block', () =>
      expect(reduceKey(at(2, 0), key('ArrowDown', { mod: true }), b)).toEqual(at(5, 0)));
    it('from an empty cell to the next data', () =>
      expect(reduceKey(at(3, 0), key('ArrowDown', { mod: true }), b)).toEqual(at(5, 0)));
    it('to the grid edge when nothing follows', () =>
      expect(reduceKey(at(6, 0), key('ArrowDown', { mod: true }), b)).toEqual(at(9, 0)));
    it('up', () => expect(reduceKey(at(6, 0), key('ArrowUp', { mod: true }), b)).toEqual(at(5, 0)));
  });
});
