import { describe, expect, it } from 'vitest';
import { formatValue, fromLocalInput, toLocalInput } from './locale.js';
import { parseSheetMeta, serializeSheetMeta } from './meta.js';
import { num, str } from './values.js';

describe('fromLocalInput', () => {
  it('de-DE', () => {
    expect(fromLocalInput('1.234,56', 'de-DE')).toEqual({ input: '1234.56' });
    expect(fromLocalInput('12,5%', 'de-DE')).toEqual({ input: '0.125', format: 'percent' });
    expect(fromLocalInput('05.01.2026', 'de-DE')).toEqual({ input: '2026-01-05', format: 'date' });
    expect(fromLocalInput('12,5', 'de-DE')).toEqual({ input: '12.5' });
    expect(fromLocalInput('hallo', 'de-DE')).toEqual({ input: 'hallo' });
    expect(fromLocalInput('2026-01-05', 'de-DE')).toEqual({ input: '2026-01-05', format: 'date' });
  });
  it('de-DE clipboard variants from Sheets/Excel', () => {
    expect(fromLocalInput('-1.234,56', 'de-DE')).toEqual({ input: '-1234.56' });
    expect(fromLocalInput(' 1.234,56 ', 'de-DE')).toEqual({ input: '1234.56' });
    expect(fromLocalInput('12,5 %', 'de-DE')).toEqual({ input: '0.125', format: 'percent' });
    expect(fromLocalInput('31.12.2026', 'de-DE')).toEqual({ input: '2026-12-31', format: 'date' });
    expect(fromLocalInput('32.13.2026', 'de-DE')).toEqual({ input: '32.13.2026' });
  });
  it('en-US', () => {
    expect(fromLocalInput('1,234.56', 'en-US')).toEqual({ input: '1234.56' });
    expect(fromLocalInput('1/5/2026', 'en-US')).toEqual({ input: '2026-01-05', format: 'date' });
    expect(fromLocalInput('-3', 'en-US')).toEqual({ input: '-3' });
    expect(fromLocalInput('7%', 'en-US')).toEqual({ input: '0.07', format: 'percent' });
  });
  it('keeps text, empty, and escaped formulas', () => {
    expect(fromLocalInput('', 'en-US')).toEqual({ input: '' });
    expect(fromLocalInput("'=x", 'de-DE')).toEqual({ input: "'=x" });
    expect(fromLocalInput('1.2.3', 'de-DE')).toEqual({ input: '1.2.3' });
  });
  it('formulas keep English names in every locale', () => {
    expect(fromLocalInput('=SUM(A1;2,5)', 'de-DE')).toEqual({ input: '=SUM(A1,2.5)' });
    expect(fromLocalInput('=SUM(A1,2.5)', 'en-US')).toEqual({ input: '=SUM(A1,2.5)' });
    expect(fromLocalInput('=IF(A1>1;"a,b";"c;d")', 'de-DE')).toEqual({
      input: '=IF(A1>1,"a,b","c;d")',
    });
  });
  it('survives an invalid locale', () => {
    expect(fromLocalInput('1,5', 'not a locale')).toEqual({ input: '1,5' });
  });
});

describe('toLocalInput', () => {
  it('inverts', () => {
    expect(toLocalInput('1234.56', 'de-DE')).toBe('1234,56');
    expect(toLocalInput('=SUM(A1,2.5)', 'de-DE')).toBe('=SUM(A1;2,5)');
    expect(toLocalInput('=SUM(A1,2.5)', 'en-US')).toBe('=SUM(A1,2.5)');
    expect(toLocalInput('abc', 'de-DE')).toBe('abc');
    expect(fromLocalInput(toLocalInput('1234.56', 'de-DE'), 'de-DE').input).toBe('1234.56');
  });
});

describe('formatValue', () => {
  it('formats by column format', () => {
    expect(
      formatValue(num(1234.56), { format: 'currency', currency: 'EUR' }, 'de-DE').replace(
        / /g,
        ' ',
      ),
    ).toBe('1.234,56 €');
    expect(formatValue(num(0.125), { format: 'percent' }, 'de-DE')).toMatch(/12,5\s?%/);
    expect(formatValue(num(46027), { format: 'date' }, 'de-DE')).toBe('05.01.2026');
    expect(formatValue(num(1234.5), { format: 'number' }, 'en-US')).toBe('1,234.50');
    expect(formatValue(num(3.7), { format: 'integer' }, 'en-US')).toBe('4');
  });
  it('plain numbers: up to 10 significant digits', () => {
    expect(formatValue(num(1 / 3), undefined, 'en-US')).toBe('0.3333333333');
    expect(formatValue(num(12345678901), undefined, 'en-US')).toBe('12345678901');
    expect(formatValue(num(1.5), undefined, 'de-DE')).toBe('1,5');
    expect(formatValue(num(0.1 + 0.2), undefined, 'en-US')).toBe('0.3');
  });
  it('non-numbers', () => {
    expect(formatValue(str('a'), { format: 'number' }, 'en-US')).toBe('a');
  });
});

describe('sheet meta', () => {
  it('defaults on invalid or null', () => {
    expect(parseSheetMeta(null)).toEqual({ version: 1, columns: {} });
    expect(parseSheetMeta('{oops')).toEqual({ version: 1, columns: {} });
    expect(serializeSheetMeta(parseSheetMeta(null))).toBeNull();
  });
  it('round-trips and keeps unknown keys', () => {
    const json = JSON.stringify({
      version: 1,
      columns: { B: { width: 120, format: 'currency', currency: 'USD' } },
      freeze: { rows: 1 },
      future: { a: 1 },
    });
    const m = parseSheetMeta(json);
    expect(m.extra).toEqual({ future: { a: 1 } });
    expect(JSON.parse(serializeSheetMeta(m) as string)).toEqual(JSON.parse(json));
  });
  it('drops invalid columns', () => {
    const m = parseSheetMeta('{"version":1,"columns":{"B":{"format":"bogus"},"c":{"width":5}}}');
    expect(m.columns).toEqual({});
  });
});
