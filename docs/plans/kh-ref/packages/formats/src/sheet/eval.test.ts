import { describe, expect, it } from 'vitest';
import { evaluate } from './eval.js';
import { parseFormula } from './parse.js';
import type { CellAddr, CellValue } from './types.js';
import { EMPTY, err, num, str } from './values.js';

const grid: Record<string, CellValue> = {
  '0,0': num(2),
  '1,0': num(3),
  '0,1': str('x'),
};
const read = (a: CellAddr) => grid[`${a.row},${a.col}`] ?? EMPTY;
const run = (src: string) =>
  evaluate(
    parseFormula(src),
    read,
    (r) => {
      const rows: CellValue[][] = [];
      for (let y = r.from.row; y <= Math.min(r.to.row, 5); y++) {
        const row: CellValue[] = [];
        for (let x = r.from.col; x <= r.to.col; x++) row.push(read({ row: y, col: x }));
        rows.push(row);
      }
      return rows;
    },
    { today: () => 1 },
  );

describe('evaluate', () => {
  it('arithmetic and precedence', () => {
    expect(run('1+2*3')).toEqual(num(7));
    expect(run('-2^2')).toEqual(num(4));
    expect(run('2^3^2')).toEqual(num(512));
    expect(run('50%')).toEqual(num(0.5));
    expect(run('A1+A2')).toEqual(num(5));
  });
  it('errors', () => {
    expect(run('1/0')).toEqual(err('#DIV/0!'));
    expect(run('B1+1')).toEqual(err('#VALUE!'));
    expect(run('FOO(1)')).toEqual(err('#NAME?'));
    expect(run('SUM(A1:')).toEqual(err('#VALUE!'));
    expect(run('1+1/0')).toEqual(err('#DIV/0!'));
  });
  it('functions over ranges and refs', () => {
    expect(run('SUM(A1:A2, 10)')).toEqual(num(15));
    expect(run('SUM(A:A)')).toEqual(num(5));
    expect(run('IF(A1>1,"big","small")')).toEqual(str('big'));
    expect(run('IFERROR(1/0,"n/a")')).toEqual(str('n/a'));
    expect(run('COUNTA(B1)')).toEqual(num(1));
  });
  it('text and comparisons', () => {
    expect(run('"a"&"b"&1')).toEqual(str('ab1'));
    expect(run('C1=0')).toEqual({ kind: 'boolean', value: true });
    expect(run('"A"="a"')).toEqual({ kind: 'boolean', value: true });
    expect(run('5<"a"')).toEqual({ kind: 'boolean', value: true });
  });
});
