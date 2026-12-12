import { describe, expect, it } from 'vitest';
import { type EvalCtx, type FnArg, FUNCTIONS, matchesCriterion } from './functions.js';
import type { CellValue } from './types.js';
import { bool, EMPTY, err, num, str } from './values.js';

const ctx: EvalCtx = { today: () => 46000 };
const v = (value: CellValue): FnArg => ({ kind: 'value', value });
const r = (...rows: CellValue[][]): FnArg => ({ kind: 'range', values: rows });
const col = (...vals: CellValue[]): FnArg => r(...vals.map((x) => [x]));
const call = (name: string, ...args: FnArg[]) =>
  (FUNCTIONS[name] as (a: FnArg[], c: EvalCtx) => CellValue)(args, ctx);

describe('SUM', () => {
  it('ignores text/booleans/empty in ranges', () => {
    expect(call('SUM', col(num(1), str('x'), bool(true), EMPTY))).toEqual(num(1));
  });
  it('coerces direct args and propagates errors', () => {
    expect(call('SUM', v(str('2')), v(bool(true)), v(num(3)))).toEqual(num(6));
    expect(call('SUM', v(str('x')))).toEqual(err('#VALUE!'));
    expect(call('SUM', col(num(1), err('#N/A')))).toEqual(err('#N/A'));
  });
});
describe('AVERAGE/MIN/MAX', () => {
  it('average', () => {
    expect(call('AVERAGE', col(num(1), num(3)))).toEqual(num(2));
    expect(call('AVERAGE', col(EMPTY))).toEqual(err('#DIV/0!'));
  });
  it('min max', () => {
    expect(call('MIN', col(num(4), num(2)))).toEqual(num(2));
    expect(call('MAX', col(num(4), num(2)))).toEqual(num(4));
    expect(call('MAX', col(EMPTY))).toEqual(num(0));
  });
});
describe('COUNT/COUNTA', () => {
  it('counts numbers only vs non-empty', () => {
    const rg = col(num(1), str('a'), EMPTY, bool(false));
    expect(call('COUNT', rg)).toEqual(num(1));
    expect(call('COUNTA', rg)).toEqual(num(3));
  });
});
describe('ROUND/ABS', () => {
  it('rounds half away from zero without float error', () => {
    expect(call('ROUND', v(num(2.345)), v(num(2)))).toEqual(num(2.35));
    expect(call('ROUND', v(num(-2.5)))).toEqual(num(-3));
    expect(call('ROUND', v(num(1234)), v(num(-2)))).toEqual(num(1200));
    expect(call('ROUND', v(err('#N/A')))).toEqual(err('#N/A'));
  });
  it('abs', () => {
    expect(call('ABS', v(num(-3)))).toEqual(num(3));
    expect(call('ABS', v(str('x')))).toEqual(err('#VALUE!'));
  });
});
describe('IF/IFERROR/AND/OR/NOT', () => {
  it('if', () => {
    expect(call('IF', v(bool(true)), v(num(1)), v(num(2)))).toEqual(num(1));
    expect(call('IF', v(num(0)), v(num(1)), v(num(2)))).toEqual(num(2));
    expect(call('IF', v(err('#N/A')), v(num(1)))).toEqual(err('#N/A'));
  });
  it('iferror', () => {
    expect(call('IFERROR', v(err('#DIV/0!')), v(num(0)))).toEqual(num(0));
    expect(call('IFERROR', v(num(5)), v(num(0)))).toEqual(num(5));
  });
  it('and or not', () => {
    expect(call('AND', v(bool(true)), v(num(1)))).toEqual(bool(true));
    expect(call('AND', v(bool(true)), v(bool(false)))).toEqual(bool(false));
    expect(call('OR', v(bool(false)), v(bool(true)))).toEqual(bool(true));
    expect(call('OR', v(err('#REF!')))).toEqual(err('#REF!'));
    expect(call('NOT', v(bool(true)))).toEqual(bool(false));
  });
});
describe('matchesCriterion', () => {
  it('handles operators and wildcards', () => {
    expect(matchesCriterion(num(6), str('>5'))).toBe(true);
    expect(matchesCriterion(num(5), str('>5'))).toBe(false);
    expect(matchesCriterion(str('x'), str('<>x'))).toBe(false);
    expect(matchesCriterion(str('Apple'), str('=a*'))).toBe(true);
    expect(matchesCriterion(str('Apple'), str('a?ple'))).toBe(true);
    expect(matchesCriterion(num(5), str('5'))).toBe(true);
    expect(matchesCriterion(num(5), num(5))).toBe(true);
    expect(matchesCriterion(str('b'), str('>a'))).toBe(true);
    expect(matchesCriterion(EMPTY, str('='))).toBe(true);
  });
});
describe('SUMIF/COUNTIF/AVERAGEIF', () => {
  const keys = col(str('a'), str('b'), str('a'));
  const nums = col(num(1), num(2), num(3));
  it('sumif', () => {
    expect(call('SUMIF', keys, v(str('a')), nums)).toEqual(num(4));
    expect(call('SUMIF', nums, v(str('>1')))).toEqual(num(5));
    expect(call('SUMIF', keys, v(err('#N/A')), nums)).toEqual(err('#N/A'));
  });
  it('countif', () => {
    expect(call('COUNTIF', nums, v(str('>1')))).toEqual(num(2));
    expect(call('COUNTIF', keys, v(str('a')))).toEqual(num(2));
  });
  it('averageif', () => {
    expect(call('AVERAGEIF', keys, v(str('a')), nums)).toEqual(num(2));
    expect(call('AVERAGEIF', keys, v(str('zzz')), nums)).toEqual(err('#DIV/0!'));
  });
});
describe('VLOOKUP', () => {
  const tbl = r([num(1), str('one')], [num(3), str('three')], [num(5), str('five')]);
  it('exact', () => {
    expect(call('VLOOKUP', v(num(3)), tbl, v(num(2)), v(bool(false)))).toEqual(str('three'));
    expect(call('VLOOKUP', v(num(4)), tbl, v(num(2)), v(bool(false)))).toEqual(err('#N/A'));
  });
  it('approximate', () => {
    expect(call('VLOOKUP', v(num(4)), tbl, v(num(2)))).toEqual(str('three'));
    expect(call('VLOOKUP', v(num(0)), tbl, v(num(2)))).toEqual(err('#N/A'));
  });
  it('bad column', () => {
    expect(call('VLOOKUP', v(num(1)), tbl, v(num(9)), v(bool(false)))).toEqual(err('#REF!'));
  });
});
describe('text', () => {
  it('concat len upper lower trim', () => {
    expect(call('CONCAT', v(str('a')), v(num(1)))).toEqual(str('a1'));
    expect(call('CONCAT', v(str('a')), v(err('#N/A')))).toEqual(err('#N/A'));
    expect(call('LEN', v(str('abc')))).toEqual(num(3));
    expect(call('UPPER', v(str('abc')))).toEqual(str('ABC'));
    expect(call('LOWER', v(str('ABC')))).toEqual(str('abc'));
    expect(call('TRIM', v(str('  a   b ')))).toEqual(str('a b'));
    expect(call('LEN', v(err('#REF!')))).toEqual(err('#REF!'));
  });
});
describe('dates', () => {
  it('today and date', () => {
    expect(call('TODAY')).toEqual(num(46000));
    expect(call('DATE', v(num(2026)), v(num(1)), v(num(5)))).toEqual(num(46027));
    expect(call('DATE', v(num(2026)), v(num(13)), v(num(1)))).toEqual(
      call('DATE', v(num(2027)), v(num(1)), v(num(1))),
    );
    expect(call('DATE', v(str('x')), v(num(1)), v(num(1)))).toEqual(err('#VALUE!'));
  });
});

describe('MIN/MAX on huge ranges', () => {
  it('does not overflow the stack with 300k values', () => {
    const vals = Array.from({ length: 300_000 }, (_, i) => num(i + 1));
    expect(call('MIN', { kind: 'range', values: vals.map((x) => [x]) } as FnArg)).toEqual(num(1));
    expect(call('MAX', { kind: 'range', values: vals.map((x) => [x]) } as FnArg)).toEqual(
      num(300_000),
    );
  });
});
