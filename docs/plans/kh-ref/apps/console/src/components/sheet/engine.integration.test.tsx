// Runs the UI against the real engine (the other UI tests use the fake one).

import { render } from 'preact';
import { act } from 'preact/test-utils';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SheetEngine } from './contract';
import { SheetController } from './controller';
import { sheetEngine } from './engine';
import { SheetView } from './SheetView';
import { single } from './selection';

const realEngine: SheetEngine = sheetEngine;

let host: HTMLDivElement;
afterEach(() => {
  if (host) {
    render(null, host);
    host.remove();
  }
  vi.useRealTimers();
});

function mount(csv: string, locale = 'en-US') {
  host = document.createElement('div');
  document.body.append(host);
  act(() =>
    render(<SheetView content={csv} locale={locale} onSave={vi.fn()} engine={realEngine} />, host),
  );
  return { grid: host.querySelector('[data-testid="sheet-grid"]') as HTMLElement };
}
const keydown = (el: Element, key: string, o: KeyboardEventInit = {}) =>
  act(() => {
    el.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...o }));
  });
const cellText = (r: number, c: number) =>
  host.querySelector(`[data-cell="${r}:${c}"]`)?.textContent;
const editor = () => host.querySelector('input[aria-label="Cell editor"]') as HTMLInputElement;
const bar = () => host.querySelector('input[aria-label="Formula bar"]') as HTMLInputElement;
const typeInto = (el: HTMLInputElement, v: string) =>
  act(() => {
    el.value = v;
    el.dispatchEvent(new Event('input', { bubbles: true }));
  });
const paste = (grid: HTMLElement, text: string) =>
  act(() => {
    const ev = new Event('paste', { bubbles: true, cancelable: true });
    Object.defineProperty(ev, 'clipboardData', { value: { getData: () => text } });
    grid.dispatchEvent(ev);
  });

describe('de-DE paste through the real engine', () => {
  it('converts 1.234,56 / 12,5% / 05.01.2026 to canonical inputs, formats and display', () => {
    const { grid } = mount('', 'de-DE');
    paste(grid, '1.234,56\t12,5%\t05.01.2026');
    const ctl = new SheetController(realEngine, 'de-DE', '', null, () => {});
    ctl.paste('1.234,56\t12,5%\t05.01.2026');
    const at = (c: number) => ctl.model.get({ row: 0, col: c });
    expect(at(0).input).toBe('1234.56');
    expect(at(0).value).toEqual({ kind: 'number', value: 1234.56 });
    expect(at(1).input).toBe('0.125');
    expect(ctl.model.cellFormat({ row: 0, col: 1 })?.format).toBe('percent');
    expect(at(2).input).toBe('2026-01-05');
    expect(ctl.model.cellFormat({ row: 0, col: 2 })?.format).toBe('date');
    // And in the mounted view.
    expect(cellText(0, 0)).toBe('1234,56');
    expect(cellText(0, 1)).toMatch(/^12,5\s?%$/);
    expect(cellText(0, 2)).toBe('05.01.2026');
  });
  it('typing a de-DE decimal stores the canonical number', () => {
    const { grid } = mount('', 'de-DE');
    keydown(grid, '1');
    typeInto(editor(), '1.234,56');
    keydown(editor(), 'Enter');
    expect(cellText(0, 0)).toBe('1234,56');
  });
});

describe('malformed formulas in the UI', () => {
  for (const [f, code] of [
    ['=SUM(A1:', '#VALUE!'],
    ['=FOO(1)', '#NAME?'],
    ['=1/0', '#DIV/0!'],
  ] as const) {
    it(`${f} shows ${code}, keeps the input, and editing continues`, () => {
      const { grid } = mount('1');
      keydown(grid, 'ArrowRight');
      keydown(grid, 'F2');
      typeInto(editor(), f);
      keydown(editor(), 'Enter');
      expect(cellText(0, 1)).toBe(code);
      // Selection moved down; go back and the input is still the typed text.
      keydown(grid, 'ArrowUp');
      expect(bar().value).toBe(f);
      // Re-edit with the fixed formula.
      keydown(grid, 'F2');
      expect(editor().value).toBe(f);
      typeInto(editor(), '=A1+1');
      keydown(editor(), 'Enter');
      expect(cellText(0, 1)).toBe('2');
    });
  }
});

describe('structure with the real engine', () => {
  beforeEach(() => vi.useFakeTimers());
  it('deleting a referenced row gives #REF! and undo restores formulas', () => {
    const ctl = new SheetController(
      realEngine,
      'en-US',
      '1,=A2\n2,=SUM(A1:A3)\n3\n',
      null,
      () => {},
    );
    ctl.deleteRows(1, 1);
    expect(ctl.model.get({ row: 0, col: 1 }).display).toBe('#REF!');
    expect(ctl.model.get({ row: 1, col: 1 }).input).toBe('');
    ctl.undo();
    expect(ctl.model.toCsv()).toBe('1,=A2\n2,=SUM(A1:A3)\n3\n');
    expect(ctl.model.get({ row: 0, col: 1 }).display).toBe('2');
  });
  it('undo/redo of column delete restores inputs, #REF!d formulas and column meta exactly', () => {
    const csv = '1,2,3,=B1+C1\n"=SUM(A1:C1)",=A1,"=SUM(B1:C1)",x\n';
    const ctl = new SheetController(realEngine, 'en-US', csv, null, () => {});
    ctl.setColumnWidth(1, 150);
    ctl.setFormat('percent');
    const metaBefore = structuredClone(ctl.model.meta());
    const csvBefore = ctl.model.toCsv();
    const displays = (c: SheetController) =>
      [0, 1].flatMap((r) => [0, 1, 2, 3].map((col) => c.model.get({ row: r, col }).display));
    const before = displays(ctl);
    ctl.sel.value = single({ row: 0, col: 1 });
    ctl.structure('delete', 'col');
    expect(ctl.model.get({ row: 0, col: 2 }).display).toBe('#REF!');
    expect(ctl.model.get({ row: 1, col: 1 }).input).toBe('=SUM(B1:B1)');
    const afterCsv = ctl.model.toCsv();
    ctl.undo();
    expect(ctl.model.toCsv()).toBe(csvBefore);
    expect(ctl.model.meta()).toEqual(metaBefore);
    expect(displays(ctl)).toEqual(before);
    ctl.redo();
    expect(ctl.model.toCsv()).toBe(afterCsv);
    expect(ctl.model.get({ row: 0, col: 2 }).display).toBe('#REF!');
    ctl.undo();
    ctl.undo();
    ctl.undo();
    expect(ctl.model.toCsv()).toBe('1,2,3,=B1+C1\n"=SUM(A1:C1)",=A1,"=SUM(B1:C1)",x\n');
  });
});
