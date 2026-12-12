import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { SheetController } from './controller';
import { fakeEngine } from './fake-sheet';
import { single } from './selection';

const make = (csv: string, locale = 'en-US', onSave = vi.fn(), meta: string | null = null) => ({
  ctl: new SheetController(fakeEngine, locale, csv, meta, onSave),
  onSave,
});
const at = (row: number, col: number) => ({ row, col });
const input = (ctl: SheetController, row: number, col: number) => ctl.model.get(at(row, col)).input;

const fmt = (ctl: SheetController, row: number, col: number) =>
  ctl.model.cellFormat(at(row, col))?.format;

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe('editing', () => {
  it('type, Enter commits and moves down', () => {
    const { ctl } = make('');
    ctl.onKey({ key: '5', shift: false, mod: false, alt: false });
    expect(ctl.edit.value?.draft).toBe('5');
    ctl.commitEdit('down');
    expect(ctl.model.get(at(0, 0)).display).toBe('5');
    expect(ctl.sel.value).toEqual(single(at(1, 0)));
  });
  it('cancel restores', () => {
    const { ctl } = make('a');
    ctl.startEdit();
    ctl.setDraft('zzz');
    ctl.cancelEdit();
    expect(input(ctl, 0, 0)).toBe('a');
    expect(ctl.edit.value).toBeNull();
  });
  it('undo/redo cells', () => {
    const { ctl } = make('a');
    ctl.startEdit('b');
    ctl.commitEdit();
    ctl.undo();
    expect(input(ctl, 0, 0)).toBe('a');
    ctl.redo();
    expect(input(ctl, 0, 0)).toBe('b');
  });
  it('delete clears selection', () => {
    const { ctl } = make('a,b');
    ctl.sel.value = { anchor: at(0, 0), focus: at(0, 1) };
    ctl.onKey({ key: 'Delete', shift: false, mod: false, alt: false });
    expect([input(ctl, 0, 0), input(ctl, 0, 1)]).toEqual(['', '']);
  });
  it('applies locale input and formats only that cell, never the column', () => {
    const { ctl } = make('', 'de-DE');
    ctl.startEdit('12,5%');
    ctl.commitEdit('down');
    ctl.startEdit('5');
    ctl.commitEdit();
    expect(input(ctl, 0, 0)).toBe('0.125');
    expect(fmt(ctl, 0, 0)).toBe('percent');
    expect(ctl.model.get(at(0, 0)).display).toBe('12.5%');
    expect(fmt(ctl, 1, 0)).toBeUndefined();
    expect(ctl.model.get(at(1, 0)).display).toBe('5');
    expect(ctl.model.meta().columns.A).toBeUndefined();
  });
  it('undo of an edit that set a cell format also reverts it; redo re-applies it', () => {
    const { ctl } = make('', 'de-DE');
    ctl.startEdit('12,5%');
    ctl.commitEdit();
    ctl.undo();
    expect(input(ctl, 0, 0)).toBe('');
    expect(fmt(ctl, 0, 0)).toBeUndefined();
    ctl.redo();
    expect(input(ctl, 0, 0)).toBe('0.125');
    expect(fmt(ctl, 0, 0)).toBe('percent');
  });
  it('a different column format does not stop the cell format; column meta is untouched', () => {
    const { ctl } = make('', 'de-DE');
    ctl.setFormat('number');
    ctl.startEdit('12,5%');
    ctl.commitEdit();
    expect(fmt(ctl, 0, 0)).toBe('percent');
    expect(ctl.model.meta().columns.A?.format).toBe('number');
    ctl.undo();
    expect(fmt(ctl, 0, 0)).toBeUndefined();
    expect(ctl.model.meta().columns.A?.format).toBe('number');
  });
  it('a column that already has the detected format needs no cell format', () => {
    const { ctl } = make('', 'de-DE');
    ctl.setFormat('percent');
    ctl.startEdit('12,5%');
    ctl.commitEdit();
    expect(fmt(ctl, 0, 0)).toBeUndefined();
  });
  it('re-typing the same value still sets the cell format, undoable on its own', () => {
    const { ctl } = make('0.125', 'de-DE');
    ctl.startEdit('12,5%');
    ctl.commitEdit();
    expect(fmt(ctl, 0, 0)).toBe('percent');
    ctl.undo();
    expect(fmt(ctl, 0, 0)).toBeUndefined();
    expect(input(ctl, 0, 0)).toBe('0.125');
  });
  it('Delete keeps the cell format', () => {
    const { ctl } = make('', 'de-DE');
    ctl.startEdit('12,5%');
    ctl.commitEdit();
    ctl.onKey({ key: 'Delete', shift: false, mod: false, alt: false });
    expect(input(ctl, 0, 0)).toBe('');
    expect(fmt(ctl, 0, 0)).toBe('percent');
  });
  it('read-only blocks edits', () => {
    const ctl = new SheetController(fakeEngine, 'en-US', 'a', null, vi.fn(), true);
    ctl.startEdit('x');
    expect(ctl.edit.value).toBeNull();
    ctl.apply([{ addr: at(0, 0), input: 'x' }]);
    expect(input(ctl, 0, 0)).toBe('a');
  });
});

describe('autosave', () => {
  it('saves once, 800ms after a burst', () => {
    const { ctl, onSave } = make('');
    for (const v of ['1', '2', '3']) {
      ctl.startEdit(v);
      ctl.commitEdit('down');
      vi.advanceTimersByTime(300);
    }
    expect(onSave).not.toHaveBeenCalled();
    vi.advanceTimersByTime(800);
    expect(onSave).toHaveBeenCalledTimes(1);
    expect(onSave).toHaveBeenCalledWith('1\n2\n3', null);
  });
  it('flush saves immediately, and only when dirty', () => {
    const { ctl, onSave } = make('');
    ctl.flush();
    expect(onSave).not.toHaveBeenCalled();
    ctl.startEdit('1');
    ctl.commitEdit();
    ctl.flush();
    expect(onSave).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(2000);
    expect(onSave).toHaveBeenCalledTimes(1);
  });
});

describe('clipboard', () => {
  it('external de-DE paste converts to canonical inputs and formats only pasted cells', () => {
    const { ctl } = make('', 'de-DE');
    ctl.paste('1.234,56\t12,5%\n3\t4,5%');
    expect([input(ctl, 0, 0), input(ctl, 0, 1)]).toEqual(['1234.56', '0.125']);
    expect(fmt(ctl, 0, 1)).toBe('percent');
    expect(fmt(ctl, 1, 1)).toBe('percent');
    expect(fmt(ctl, 0, 0)).toBeUndefined();
    expect(fmt(ctl, 2, 1)).toBeUndefined();
    expect(ctl.model.meta().columns.B).toBeUndefined();
  });
  it('undo of a de-DE paste reverts cells and cell formats together', () => {
    const { ctl } = make('', 'de-DE');
    ctl.paste('1.234,56\t12,5%');
    ctl.undo();
    expect([input(ctl, 0, 0), input(ctl, 0, 1)]).toEqual(['', '']);
    expect(fmt(ctl, 0, 1)).toBeUndefined();
    ctl.redo();
    expect(fmt(ctl, 0, 1)).toBe('percent');
    expect(input(ctl, 0, 1)).toBe('0.125');
  });
  it('internal copy/paste carries cell formats', () => {
    const { ctl } = make('', 'de-DE');
    ctl.startEdit('12,5%');
    ctl.commitEdit();
    const t = ctl.copyText();
    ctl.sel.value = single(at(2, 2));
    ctl.paste(t);
    expect(fmt(ctl, 2, 2)).toBe('percent');
    ctl.undo();
    expect(fmt(ctl, 2, 2)).toBeUndefined();
  });
  it('fill down and right copy cell formats', () => {
    const { ctl } = make('', 'de-DE');
    ctl.startEdit('12,5%');
    ctl.commitEdit();
    ctl.sel.value = { anchor: at(0, 0), focus: at(2, 0) };
    ctl.fill('down');
    expect([fmt(ctl, 1, 0), fmt(ctl, 2, 0)]).toEqual(['percent', 'percent']);
    ctl.sel.value = { anchor: at(0, 0), focus: at(0, 1) };
    ctl.fill('right');
    expect(fmt(ctl, 0, 1)).toBe('percent');
  });
  it('internal copy shifts relative refs', () => {
    const { ctl } = make('1,=A1');
    ctl.sel.value = single(at(0, 1));
    const text = ctl.copyText();
    ctl.sel.value = single(at(1, 1));
    ctl.paste(text);
    expect(input(ctl, 1, 1)).toBe('=A2');
  });
  it('single value fills the selection', () => {
    const { ctl } = make('x');
    ctl.copyText();
    ctl.sel.value = { anchor: at(1, 0), focus: at(3, 0) };
    ctl.paste('x');
    expect([1, 2, 3].map((r) => input(ctl, r, 0))).toEqual(['x', 'x', 'x']);
  });
  it('cut clears the source', () => {
    const { ctl } = make('x');
    expect(ctl.cutText()).toBe('x');
    expect(input(ctl, 0, 0)).toBe('');
  });
});

describe('fill', () => {
  it('Ctrl+D fills down from the top row with shifted formulas', () => {
    const { ctl } = make('1,=A1\n,\n,');
    ctl.sel.value = { anchor: at(0, 1), focus: at(2, 1) };
    ctl.onKey({ key: 'd', shift: false, mod: true, alt: false });
    expect([1, 2].map((r) => input(ctl, r, 1))).toEqual(['=A2', '=A3']);
  });
  it('single selected row fills from the row above', () => {
    const { ctl } = make('7\n');
    ctl.sel.value = single(at(1, 0));
    ctl.fill('down');
    expect(input(ctl, 1, 0)).toBe('7');
  });
  it('Ctrl+R fills right', () => {
    const { ctl } = make('1,,');
    ctl.sel.value = { anchor: at(0, 0), focus: at(0, 2) };
    ctl.fill('right');
    expect([1, 2].map((c) => input(ctl, 0, c))).toEqual(['1', '1']);
  });
});

describe('structure and format', () => {
  it('deleteRows is undoable', () => {
    const { ctl } = make('a\nb\nc');
    ctl.sel.value = single(at(1, 0));
    ctl.structure('delete', 'row');
    expect(ctl.model.toCsv()).toBe('a\nc');
    ctl.undo();
    expect(ctl.model.toCsv()).toBe('a\nb\nc');
    ctl.redo();
    expect(ctl.model.toCsv()).toBe('a\nc');
  });
  it('insert row above/below and cols use selection extent', () => {
    const { ctl } = make('a\nb');
    ctl.sel.value = single(at(0, 0));
    ctl.structure('insert-after', 'row');
    expect(ctl.model.toCsv()).toBe('a\n\nb');
    ctl.structure('insert-before', 'col');
    expect(input(ctl, 0, 1)).toBe('a');
  });
  it('setFormat updates meta and is undoable; Automatic clears it', () => {
    const { ctl } = make('1');
    ctl.setFormat('percent');
    expect(ctl.model.meta().columns.A?.format).toBe('percent');
    ctl.setFormat(undefined);
    expect(ctl.model.meta().columns.A).toBeUndefined();
    ctl.undo();
    expect(ctl.model.meta().columns.A?.format).toBe('percent');
  });
  it('column width has a minimum and is persisted via meta', () => {
    const { ctl, onSave } = make('1');
    ctl.setColumnWidth(0, 10);
    expect(ctl.colWidth(0)).toBe(40);
    ctl.setColumnWidth(0, 150);
    ctl.flush();
    expect(onSave.mock.calls[0]?.[1]).toContain('150');
  });
});
