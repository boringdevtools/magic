import { describe, expect, it } from 'vitest';
import { structuralMergers } from '../merge.js';
import { mergeSheetCsv, mergeSheetMeta } from './merge.js';

describe('mergeSheetCsv', () => {
  const base = '1,2,3\n4,5,6\n7,8,9\n';
  it('merges disjoint cell edits and keeps untouched rows verbatim', () => {
    const local = '10,2,3\n4,5,6\n7,8,9\n';
    const remote = '1,2,3\n4,5,6\n7,8,"9,5"\n';
    expect(mergeSheetCsv(base, local, remote)).toEqual({
      clean: true,
      content: '10,2,3\n4,5,6\n7,8,"9,5"\n',
    });
  });
  it('takes the other side when one is unchanged', () => {
    expect(mergeSheetCsv(base, base, '1,2,0\n4,5,6\n7,8,9\n')).toEqual({
      clean: true,
      content: '1,2,0\n4,5,6\n7,8,9\n',
    });
  });
  it('conflicts when the same cell changed differently', () => {
    expect(mergeSheetCsv(base, '9,2,3\n4,5,6\n7,8,9\n', '8,2,3\n4,5,6\n7,8,9\n')).toEqual({
      clean: false,
    });
  });
  it('is clean when both sides made the same edit', () => {
    const both = '9,2,3\n4,5,6\n7,8,9\n';
    expect(mergeSheetCsv(base, both, both)).toEqual({ clean: true, content: both });
  });
  it('defers to diff3 when rows were added or removed', () => {
    expect(mergeSheetCsv(base, `${base}a,b,c\n`, `${base}d,e,f\n`)).toBeNull();
    expect(mergeSheetCsv(base, `${base}a,b,c\n`, '1,2,3\n4,5,7\n7,8,9\n')).toBeNull();
    expect(mergeSheetCsv(base, '1,2,3,4\n4,5,6\n7,8,9\n', '1,2,0\n4,5,6\n7,8,9\n')).toBeNull();
  });
  it('is registered for .sheet.csv and .sheet.json', () => {
    expect(structuralMergers['.sheet.csv']).toBe(mergeSheetCsv);
    expect(structuralMergers['.sheet.json']).toBe(mergeSheetMeta);
  });
});

describe('mergeSheetMeta', () => {
  const j = (columns: object, extra: object = {}) =>
    JSON.stringify({ version: 1, columns, ...extra });
  it('merges widths on different columns', () => {
    const r = mergeSheetMeta(j({}), j({ A: { width: 120 } }), j({ B: { width: 80 } }));
    expect(r?.clean).toBe(true);
    if (r?.clean)
      expect(JSON.parse(r.content).columns).toEqual({ A: { width: 120 }, B: { width: 80 } });
  });
  it('merges different fields of one column', () => {
    const r = mergeSheetMeta(j({}), j({ A: { width: 120 } }), j({ A: { format: 'percent' } }));
    if (r?.clean)
      expect(JSON.parse(r.content).columns.A).toEqual({ width: 120, format: 'percent' });
    else throw new Error('expected clean');
  });
  it('conflicts when the same key differs', () => {
    expect(mergeSheetMeta(j({}), j({ A: { width: 120 } }), j({ A: { width: 90 } }))).toEqual({
      clean: false,
    });
  });
  it('treats missing sidecar as defaults and merges unknown keys', () => {
    const r = mergeSheetMeta('', j({}, { x: 1 }), j({}, { y: 2 }));
    if (r?.clean) expect(JSON.parse(r.content)).toMatchObject({ x: 1, y: 2 });
    else throw new Error('expected clean');
  });
  it('returns null for invalid JSON', () => {
    expect(mergeSheetMeta('{}', '{oops', '{}')).toBeNull();
  });
});

describe('mergeSheetCsv quoting', () => {
  it('keeps grids aligned when a field has a mid-field quote', () => {
    expect(mergeSheetCsv('x,5" tall\ny,1\n', 'x2,5" tall\ny,1\n', 'x,5" tall\ny,2\n')).toEqual({
      clean: true,
      content: 'x2,5" tall\ny,2\n',
    });
  });
});

describe('mergeSheetMeta cells', () => {
  const j = (cells: object) => JSON.stringify({ version: 1, columns: {}, cells });
  it('merges formats of different cells', () => {
    const r = mergeSheetMeta(
      j({}),
      j({ A1: { format: 'percent' } }),
      j({ B2: { format: 'date' } }),
    );
    if (!r?.clean) throw new Error('expected clean');
    expect(JSON.parse(r.content).cells).toEqual({
      A1: { format: 'percent' },
      B2: { format: 'date' },
    });
  });
  it('conflicts when the same cell differs', () => {
    expect(
      mergeSheetMeta(j({}), j({ A1: { format: 'percent' } }), j({ A1: { format: 'date' } })),
    ).toEqual({ clean: false });
  });
});
