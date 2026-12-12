import { describe, expect, it } from 'vitest';
import { colToLetters, lettersToCol, parseA1, toA1 } from './addr.js';

describe('addr', () => {
  it('converts columns', () => {
    expect(colToLetters(0)).toBe('A');
    expect(colToLetters(25)).toBe('Z');
    expect(colToLetters(26)).toBe('AA');
    expect(colToLetters(701)).toBe('ZZ');
    for (let i = 0; i <= 2000; i++) expect(lettersToCol(colToLetters(i))).toBe(i);
  });
  it('parses A1', () => {
    expect(parseA1('$B$3')).toEqual({ row: 2, col: 1 });
    expect(parseA1('a1')).toEqual({ row: 0, col: 0 });
    expect(parseA1('A0')).toBeNull();
    expect(parseA1('hello')).toBeNull();
    expect(toA1({ row: 9, col: 27 })).toBe('AB10');
  });
});
