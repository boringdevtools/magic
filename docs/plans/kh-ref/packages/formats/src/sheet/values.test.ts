import { describe, expect, it } from 'vitest';
import {
  bool,
  compareValues,
  EMPTY,
  num,
  parseLiteral,
  str,
  toBool,
  toNumber,
  toText,
} from './values.js';

describe('parseLiteral', () => {
  it('parses canonical input', () => {
    expect(parseLiteral('12.5')).toEqual(num(12.5));
    expect(parseLiteral('TRUE')).toEqual(bool(true));
    expect(parseLiteral('2026-01-05')).toEqual({ kind: 'number', value: 46027 });
    expect(parseLiteral("'=x")).toEqual(str('=x'));
    expect(parseLiteral('')).toEqual(EMPTY);
    expect(parseLiteral('2026-02-31')).toEqual(str('2026-02-31'));
    expect(parseLiteral('abc')).toEqual(str('abc'));
  });
});

describe('coercion', () => {
  it('toNumber', () => {
    expect(toNumber(EMPTY)).toBe(0);
    expect(toNumber(bool(true))).toBe(1);
    expect(toNumber(str('3.5'))).toBe(3.5);
    expect(toNumber(str('x'))).toBe('#VALUE!');
  });
  it('toText / toBool', () => {
    expect(toText(num(1.5))).toBe('1.5');
    expect(toText(num(0.1 + 0.2))).toBe('0.3');
    expect(toText(bool(false))).toBe('FALSE');
    expect(toBool(str('true'))).toBe(true);
    expect(toBool(num(0))).toBe(false);
    expect(toBool(str('x'))).toBe('#VALUE!');
  });
  it('compareValues orders number < string < boolean', () => {
    expect(compareValues(num(5), str('a'))).toBe(-1);
    expect(compareValues(str('a'), bool(false))).toBe(-1);
    expect(compareValues(str('A'), str('a'))).toBe(0);
    expect(compareValues(num(2), num(1))).toBe(1);
  });
});
