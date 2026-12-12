import { describe, expect, it, vi } from 'vitest';
import { DepGraph } from './graph.js';
import { parseSheetMeta } from './meta.js';
import { createSheet } from './model.js';
import { rewriteForStructure, shiftFormula } from './shift.js';

const A = (row: number, col: number) => ({ row, col });

describe('round trip', () => {
  const fixtures: Record<string, string> = {
    plain: 'a,b\n1,2\n',
    'no trailing newline': 'a,b\n1,2',
    crlf: 'a,b\r\n1,2\r\n',
    'quoted commas': '"a,b",c\n"x ""y"" z",2\n',
    'embedded newlines': '"line1\nline2",x\n"c\r\nd",y\n',
    'trailing empties': 'a,,\n,,\n1,2,\n',
    'blank lines': 'a\n\n\nb\n',
    formulas: '1,2,"=SUM(A1,B1)"\n',
    mixed: 'a\r\nb\nc\r\n',
    empty: '',
    'only newline': '\n',
    'empty quoted cell': 'a,"",b\n"",\n',
    'quoted cell with only quotes': '"""",x\n',
    'trailing empty cells, no final newline': 'a,b,,',
    'trailing comma then newline': 'a,\n',
    'mixed endings, no final newline': 'a\r\nb\nc',
    'CR only': 'a\rb\r',
    'quoted embedded CRLF, no final newline': 'x,"p\r\nq"',
    'quote in middle of unquoted cell': 'a"b,c\n',
    'quoted cell that needs no quotes': '"plain",b\n',
    'surrounding spaces': ' a , b \n',
    'blank CRLF lines': 'a\r\n\r\n\r\nb\r\n\r\n',
    'formula with quoted comma': '"=SUM(A1,B1)",1\n',
  };
  for (const [name, text] of Object.entries(fixtures)) {
    it(`is byte-identical: ${name}`, () => {
      expect(createSheet(text).toCsv()).toBe(text);
    });
  }
  it('unchanged rows survive edits elsewhere byte for byte', () => {
    const s = createSheet('"a,b",""\r\n"x\ny",\r\nz,,\n');
    s.set(A(2, 0), 'q');
    expect(s.toCsv()).toBe('"a,b",""\r\n"x\ny",\r\nq\n');
  });
  it('re-quotes edited cells holding quotes and newlines', () => {
    const s = createSheet('a\r\n');
    s.set(A(0, 1), 'he said "hi"\nbye');
    expect(s.toCsv()).toBe('a,"he said ""hi""\nbye"\r\n');
    expect(createSheet(s.toCsv()).get(A(0, 1)).input).toBe('he said "hi"\nbye');
  });
  it('re-emits only edited rows', () => {
    const s = createSheet('"a,b",c\r\n1,2\r\n3,4\r\n');
    s.set(A(1, 0), '9');
    expect(s.toCsv()).toBe('"a,b",c\r\n9,2\r\n3,4\r\n');
  });
  it('quotes minimally and keeps no-trailing-newline', () => {
    const s = createSheet('a');
    s.set(A(0, 1), 'x,y');
    s.set(A(0, 2), '=SUM(A1,B1)');
    expect(s.toCsv()).toBe('a,"x,y","=SUM(A1,B1)"');
  });
  it('appends rows with the dominant line ending', () => {
    const s = createSheet('a\r\nb\r\n');
    s.set(A(3, 0), 'c');
    expect(s.toCsv()).toBe('a\r\nb\r\n\r\nc\r\n');
  });
  it('trims trailing empty cells/rows of edited rows', () => {
    const s = createSheet('a,b\n1,2\n');
    s.set(A(1, 1), '');
    s.set(A(1, 0), '');
    expect(s.toCsv()).toBe('a,b\n');
  });
});

describe('values and recalculation', () => {
  it('computes formulas and reports changed dependents', () => {
    const s = createSheet('1,2,=A1+B1\n=C1*2\n');
    expect(s.get(A(0, 2)).value).toEqual({ kind: 'number', value: 3 });
    expect(s.get(A(1, 0)).display).toBe('6');
    const changed = s.set(A(0, 0), '10');
    expect(changed).toEqual(expect.arrayContaining([A(0, 0), A(0, 2), A(1, 0)]));
    expect(s.get(A(1, 0)).display).toBe('24');
  });
  it('does not report unchanged dependents', () => {
    const s = createSheet('1,=IF(A1>0,1,0)\n');
    expect(s.set(A(0, 0), '5')).toEqual([A(0, 0)]);
  });
  it('shows errors and keeps input', () => {
    const s = createSheet('=1/0,=SUM(A1:,=FOO(1)\n');
    expect(s.get(A(0, 0)).display).toBe('#DIV/0!');
    expect(s.get(A(0, 1)).display).toBe('#VALUE!');
    expect(s.get(A(0, 2)).display).toBe('#NAME?');
    expect(s.get(A(0, 1)).input).toBe('=SUM(A1:');
  });
  it('malformed formulas show an error, keep input, and are replaceable', () => {
    const s = createSheet('1,2\n');
    for (const f of ['=SUM(A1:', '=FOO(1)', '=1/0', '=(', '=A1+', '=SUM(', '="abc', '=)']) {
      expect(() => s.set(A(0, 2), f)).not.toThrow();
      expect(s.get(A(0, 2)).input).toBe(f);
      expect(s.get(A(0, 2)).value.kind).toBe('error');
      expect(s.get(A(0, 2)).display).toMatch(/^#/);
    }
    s.set(A(0, 2), '=A1+B1');
    expect(s.get(A(0, 2)).display).toBe('3');
    expect(s.toCsv()).toBe('1,2,=A1+B1\n');
  });
  it('errors propagate to dependents and clear when fixed', () => {
    const s = createSheet('=1/0,=A1+1,"=IFERROR(A1,7)"\n');
    expect(s.get(A(0, 1)).display).toBe('#DIV/0!');
    expect(s.get(A(0, 2)).display).toBe('7');
    s.set(A(0, 0), '4');
    expect(s.get(A(0, 1)).display).toBe('5');
  });
  it('flags cycles and recovers', () => {
    const s = createSheet('=B1,=A1,=A1+1\n');
    expect(s.get(A(0, 0)).display).toBe('#CYCLE!');
    expect(s.get(A(0, 1)).display).toBe('#CYCLE!');
    expect(s.get(A(0, 2)).display).toBe('#CYCLE!');
    s.set(A(0, 0), '5');
    expect(s.get(A(0, 1)).display).toBe('5');
    expect(s.get(A(0, 2)).display).toBe('6');
  });
  it('whole-column sums follow far edits', () => {
    const s = createSheet('1,=SUM(A:A)\n2\n');
    expect(s.get(A(0, 1)).display).toBe('3');
    s.set(A(499, 0), '10');
    expect(s.get(A(0, 1)).display).toBe('13');
    expect(s.size()).toEqual({ rows: 500, cols: 2 });
  });
  it('size tracks edits', () => {
    const s = createSheet('a,b\nc\n');
    expect(s.size()).toEqual({ rows: 2, cols: 2 });
    s.set(A(0, 1), '');
    expect(s.size()).toEqual({ rows: 2, cols: 1 });
    s.set(A(1, 0), '');
    expect(s.size()).toEqual({ rows: 1, cols: 1 });
  });
  it('escaped literals and dates display', () => {
    const s = createSheet("'=x,2026-01-05\n", { locale: 'de-DE' });
    expect(s.get(A(0, 0)).display).toBe('=x');
    expect(s.get(A(0, 1)).display).toBe('05.01.2026');
  });
  it('applies column formats and exposes meta', () => {
    const s = createSheet('1234.5\n', { locale: 'de-DE' });
    s.setColumnMeta(0, { format: 'currency', currency: 'EUR' });
    expect(s.get(A(0, 0)).display.replace(/ /g, ' ')).toBe('1.234,50 €');
    expect(JSON.parse(s.toMetaJson() as string).columns.A.format).toBe('currency');
    s.setColumnMeta(0, undefined);
    expect(s.toMetaJson()).toBeNull();
  });
  it('setMany recalculates once', () => {
    const s = createSheet('=SUM(A1:A3)\n');
    const spy = vi.spyOn(DepGraph.prototype, 'dependentsOf');
    s.setMany([
      { addr: A(0, 0), input: '1' },
      { addr: A(1, 0), input: '2' },
      { addr: A(2, 0), input: '3' },
    ]);
    expect(spy).toHaveBeenCalledTimes(1);
    expect(s.get(A(0, 0)).display).toBe('1');
    spy.mockRestore();
  });
});

describe('structure', () => {
  it('delete over a referenced row gives #REF!, ranges shrink', () => {
    const s = createSheet('1,=A2\n2,=SUM(A1:A10)\n3\n4\n5\n6\n');
    s.deleteRows(1, 1);
    expect(s.get(A(0, 1)).input).toBe('=#REF!');
    expect(s.get(A(0, 1)).display).toBe('#REF!');
    const t = createSheet('1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n=SUM(A1:A10)\n');
    t.deleteRows(4, 1);
    expect(t.get(A(9, 0)).input).toBe('=SUM(A1:A9)');
    expect(t.get(A(9, 0)).display).toBe('50');
  });
  it('delete across the end of a range shrinks it', () => {
    const s = createSheet('1\n2\n3\n4\n=SUM(A2:A4)\n');
    s.deleteRows(2, 2);
    expect(s.get(A(2, 0)).input).toBe('=SUM(A2:A2)');
    expect(s.get(A(2, 0)).display).toBe('2');
  });
  it('delete across the start of a range shrinks it', () => {
    const s = createSheet('1\n2\n3\n4\n=SUM(A2:A4)\n');
    s.deleteRows(0, 2);
    expect(s.get(A(2, 0)).input).toBe('=SUM(A1:A2)');
    expect(s.get(A(2, 0)).display).toBe('7');
  });
  it('deleting a whole range gives #REF!', () => {
    const s = createSheet('1\n2\n3\n=SUM(A1:A2)\n');
    s.deleteRows(0, 2);
    expect(s.get(A(1, 0)).display).toBe('#REF!');
    expect(s.get(A(1, 0)).input).toBe('=SUM(#REF!)');
  });
  it('column delete across a range end shrinks it; covering it gives #REF!', () => {
    const s = createSheet('1,2,3,4,=SUM(B1:D1),=SUM(B1:C1)\n');
    s.deleteCols(2, 2);
    expect(s.get(A(0, 2)).input).toBe('=SUM(B1:B1)');
    expect(s.get(A(0, 2)).display).toBe('2');
    expect(s.get(A(0, 3)).input).toBe('=SUM(B1:B1)');
    s.deleteCols(1, 1);
    expect(s.get(A(0, 1)).display).toBe('#REF!');
    expect(s.get(A(0, 2)).display).toBe('#REF!');
  });
  it('#REF! propagates to dependents and clears when fixed', () => {
    const s = createSheet('1,=A1,=B1+1\n');
    s.deleteCols(0, 1);
    expect(s.get(A(0, 0)).display).toBe('#REF!');
    expect(s.get(A(0, 1)).display).toBe('#REF!');
    s.set(A(0, 0), '=1');
    expect(s.get(A(0, 1)).display).toBe('2');
  });
  it('insert rows shifts references and expands ranges', () => {
    const s = createSheet('1\n2\n=SUM(A1:A2)+A2\n');
    s.insertRows(1, 1);
    expect(s.get(A(3, 0)).input).toBe('=SUM(A1:A3)+A3');
    expect(s.get(A(3, 0)).display).toBe('5');
  });
  it('insertCols shifts formulas and sidecar keys', () => {
    const s = createSheet('1,2,=C1\n');
    s.setColumnMeta(2, { width: 150 });
    s.insertCols(1, 1);
    expect(s.get(A(0, 3)).input).toBe('=D1');
    expect(s.meta().columns.D).toEqual({ width: 150 });
    expect(s.meta().columns.C).toBeUndefined();
  });
  it('deleteCols removes keys and rewrites', () => {
    const s = createSheet('1,2,3,=C1\n');
    s.setColumnMeta(1, { width: 99 });
    s.deleteCols(1, 1);
    expect(s.get(A(0, 2)).input).toBe('=B1');
    expect(s.meta().columns).toEqual({});
    s.deleteCols(1, 1);
    expect(s.get(A(0, 1)).display).toBe('#REF!');
  });
  it('structure edits only dirty changed rows', () => {
    const s = createSheet('1\r\n=A1\r\n3\r\n');
    s.insertRows(2, 1);
    expect(s.toCsv()).toBe('1\r\n=A1\r\n\r\n3\r\n');
  });
});

describe('shiftFormula / rewriteForStructure', () => {
  it('shifts relative refs only', () => {
    expect(shiftFormula('=A1+$B$1', 1, 1)).toBe('=B2+$B$1');
    expect(shiftFormula('=SUM(A1:B2)', 1, 0)).toBe('=SUM(A2:B3)');
    expect(shiftFormula('=A$1+$A1', 2, 2)).toBe('=C$1+$A3');
    expect(shiftFormula('=A1', -1, 0)).toBe('=#REF!');
    expect(shiftFormula('=B:B', 5, 1)).toBe('=C:C');
    expect(shiftFormula('=LOG10(A1)&"A1"', 1, 0)).toBe('=LOG10(A2)&"A1"');
    expect(shiftFormula('text', 1, 1)).toBe('text');
    expect(shiftFormula('=A1&"abc', 1, 1)).toBe('=A1&"abc');
  });
  it('rewrites for structure', () => {
    const del = { axis: 'col', at: 1, count: 1, kind: 'delete' } as const;
    expect(rewriteForStructure('=A1+B1+C1', del)).toBe('=A1+#REF!+B1');
    expect(rewriteForStructure('=B:D', del)).toBe('=B:C');
    expect(rewriteForStructure('=A1', { axis: 'row', at: 0, count: 2, kind: 'insert' })).toBe(
      '=A3',
    );
    expect(rewriteForStructure('=B:B', { axis: 'row', at: 0, count: 2, kind: 'insert' })).toBe(
      '=B:B',
    );
  });
});

describe('cell formats', () => {
  const meta = (cells: Record<string, object>) => ({ version: 1 as const, columns: {}, cells });
  it('displays the cell format over the column format; others stay automatic', () => {
    const s = createSheet('0.5,0.5\n0.5,0.5\n');
    s.setCellFormat(A(0, 0), { format: 'percent' });
    expect(s.cellFormat(A(0, 0))).toEqual({ format: 'percent' });
    expect(s.get(A(0, 0)).display).toMatch(/^50\s?%$/);
    expect(s.get(A(1, 0)).display).toBe('0.5');
    s.setColumnMeta(1, { format: 'integer' });
    s.setCellFormat(A(0, 1), { format: 'percent' });
    expect(s.get(A(0, 1)).display).toMatch(/^50\s?%$/);
    expect(s.get(A(1, 1)).display).toBe('1');
  });
  it('round-trips through the sidecar and is null when cleared', () => {
    const s = createSheet('1\n');
    expect(s.toMetaJson()).toBeNull();
    s.setCellFormat(A(2, 1), { format: 'currency', currency: 'USD' });
    const json = s.toMetaJson() as string;
    expect(JSON.parse(json).cells).toEqual({ B3: { format: 'currency', currency: 'USD' } });
    const t = createSheet('1\n', { meta: parseSheetMeta(json) });
    expect(t.cellFormat(A(2, 1))).toEqual({ format: 'currency', currency: 'USD' });
    t.setCellFormat(A(2, 1), undefined);
    expect(t.toMetaJson()).toBeNull();
  });
  it('ignores invalid cell entries when parsing', () => {
    const m = parseSheetMeta(
      JSON.stringify(
        meta({ B3: { format: 'nope' }, x: { format: 'date' }, C1: { format: 'date' } }),
      ),
    );
    expect(m.cells).toEqual({ C1: { format: 'date' } });
  });
  it('moves and drops cell formats with row and column changes', () => {
    const s = createSheet('a,b,c\nd,e,f\ng,h,i\n');
    s.setCellFormat(A(1, 1), { format: 'percent' });
    s.setCellFormat(A(2, 2), { format: 'date' });
    s.insertRows(0, 2);
    expect(s.meta().cells).toEqual({ B4: { format: 'percent' }, C5: { format: 'date' } });
    s.deleteRows(3, 1);
    expect(s.meta().cells).toEqual({ C4: { format: 'date' } });
    s.insertCols(0, 1);
    expect(s.meta().cells).toEqual({ D4: { format: 'date' } });
    s.deleteCols(2, 2);
    expect(s.toMetaJson()).toBeNull();
  });
});
