import { describe, expect, it } from 'vitest';
import { formulaRefs, parseFormula } from './parse.js';

describe('parseFormula', () => {
  it('respects precedence', () => {
    expect(parseFormula('1+2*3^2')).toEqual({
      type: 'binary',
      op: '+',
      left: { type: 'num', value: 1 },
      right: {
        type: 'binary',
        op: '*',
        left: { type: 'num', value: 2 },
        right: {
          type: 'binary',
          op: '^',
          left: { type: 'num', value: 3 },
          right: { type: 'num', value: 2 },
        },
      },
    });
  });
  it('unary binds tighter than ^', () => {
    expect(parseFormula('-2^2')).toEqual({
      type: 'binary',
      op: '^',
      left: { type: 'unary', op: '-', arg: { type: 'num', value: 2 } },
      right: { type: 'num', value: 2 },
    });
  });
  it('^ is right associative', () => {
    const e = parseFormula('2^3^2');
    expect(e.type === 'binary' && e.right.type).toBe('binary');
  });
  it('parses calls, ranges, case-insensitive names', () => {
    const e = parseFormula('sum(A1:B2, 3)');
    expect(e.type).toBe('call');
    if (e.type === 'call') {
      expect(e.name).toBe('SUM');
      expect(e.args).toHaveLength(2);
      expect(e.args[0]?.type).toBe('range');
    }
  });
  it('parses whole columns', () => {
    const e = parseFormula('B:B');
    expect(e.type === 'range' && e.wholeCol).toBe(true);
    expect(formulaRefs(e)).toEqual([
      { from: { row: 0, col: 1 }, to: { row: 1048575, col: 1 }, wholeCol: true },
    ]);
  });
  it('parses strings with escaped quotes, percent, absolute refs', () => {
    expect(parseFormula('"a""b"')).toEqual({ type: 'str', value: 'a"b' });
    expect(parseFormula('50%')).toEqual({ type: 'percent', arg: { type: 'num', value: 50 } });
    expect(parseFormula('$A$1')).toMatchObject({ type: 'ref', absRow: true, absCol: true });
    expect(parseFormula('A1<>B1')).toMatchObject({ type: 'binary', op: '<>' });
  });
  it('turns syntax errors into error nodes', () => {
    expect(parseFormula('SUM(A1:')).toEqual({ type: 'error', code: '#VALUE!' });
    expect(parseFormula('FOO')).toEqual({ type: 'error', code: '#NAME?' });
    expect(parseFormula('1+')).toEqual({ type: 'error', code: '#VALUE!' });
    expect(parseFormula('"abc')).toEqual({ type: 'error', code: '#VALUE!' });
    expect(parseFormula('')).toEqual({ type: 'error', code: '#VALUE!' });
    expect(parseFormula('1 @ 2')).toEqual({ type: 'error', code: '#VALUE!' });
  });
  it('collects refs', () => {
    expect(formulaRefs(parseFormula('A1+SUM(B1:C3)'))).toEqual([
      { row: 0, col: 0 },
      { from: { row: 0, col: 1 }, to: { row: 2, col: 2 }, wholeCol: false },
    ]);
  });
  it('accepts error literals', () => {
    expect(parseFormula('#REF!+1')).toMatchObject({
      type: 'binary',
      left: { type: 'error', code: '#REF!' },
    });
  });
});

describe('parseFormula nesting', () => {
  it('returns an error node instead of throwing on absurd nesting', () => {
    expect(parseFormula(`${'('.repeat(20000)}1${')'.repeat(20000)}`)).toEqual({
      type: 'error',
      code: '#VALUE!',
    });
  });
});
