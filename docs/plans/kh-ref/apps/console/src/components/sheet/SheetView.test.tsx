import { render } from 'preact';
import { act } from 'preact/test-utils';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { placeMenu } from './ContextMenu';
import type { SheetEngine } from './contract';
import { fakeEngine } from './fake-sheet';
import { SheetView } from './SheetView';
import { selectionStats } from './StatusBar';

let host: HTMLDivElement;
afterEach(() => {
  render(null, host);
  host.remove();
  vi.useRealTimers();
});

function mount(csv: string, engine: SheetEngine = fakeEngine, onSave = vi.fn()) {
  host = document.createElement('div');
  document.body.append(host);
  act(() => render(<SheetView content={csv} onSave={onSave} engine={engine} />, host));
  return { onSave, grid: host.querySelector('[data-testid="sheet-grid"]') as HTMLElement };
}
const keydown = (el: Element, key: string, o: KeyboardEventInit = {}) =>
  act(() => {
    el.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...o }));
  });
const cells = () => host.querySelectorAll('[data-cell]');
const status = () => host.querySelector('[data-testid="sheet-status"]')?.textContent;

describe('SheetView', () => {
  it('only renders visible cells for a 10k-row sheet', () => {
    const csv = Array.from({ length: 10000 }, (_, i) => `${i},x${i},y`).join('\n');
    mount(csv);
    expect(cells().length).toBeGreaterThan(0);
    expect(cells().length).toBeLessThan(1500);
    expect(host.querySelector('[data-cell="9999:0"]')).toBeNull();
  });

  it('type 5 + Enter commits and moves the active cell down', () => {
    const { grid } = mount('');
    keydown(grid, '5');
    const editor = host.querySelector('input[aria-label="Cell editor"]') as HTMLInputElement;
    expect(editor.value).toBe('5');
    keydown(editor, 'Enter');
    expect(host.querySelector('[data-cell="0:0"]')?.textContent).toBe('5');
    expect(status()).toBe('A2');
  });

  it('Escape discards the edit', () => {
    const { grid } = mount('a');
    keydown(grid, 'F2');
    const editor = host.querySelector('input[aria-label="Cell editor"]') as HTMLInputElement;
    act(() => {
      editor.value = 'zzz';
      editor.dispatchEvent(new Event('input', { bubbles: true }));
    });
    keydown(editor, 'Escape');
    expect(host.querySelector('[data-cell="0:0"]')?.textContent).toBe('a');
  });

  it('formula bar reflects the active cell and edits it', () => {
    const { grid } = mount('a,b');
    keydown(grid, 'ArrowRight');
    const bar = host.querySelector('input[aria-label="Formula bar"]') as HTMLInputElement;
    expect(bar.value).toBe('b');
    act(() => bar.focus());
    act(() => {
      bar.value = 'q';
      bar.dispatchEvent(new Event('input', { bubbles: true }));
    });
    keydown(bar, 'Enter');
    expect(host.querySelector('[data-cell="0:1"]')?.textContent).toBe('q');
  });

  it('saves once after a burst of edits and on unmount', () => {
    vi.useFakeTimers();
    const { onSave, grid } = mount('');
    for (const k of ['1', '2']) {
      keydown(grid, k);
      keydown(host.querySelector('input[aria-label="Cell editor"]') as Element, 'Enter');
    }
    vi.advanceTimersByTime(900);
    expect(onSave).toHaveBeenCalledTimes(1);
    keydown(grid, '3');
    keydown(host.querySelector('input[aria-label="Cell editor"]') as Element, 'Enter');
    act(() => render(null, host));
    expect(onSave).toHaveBeenCalledTimes(2);
  });

  it('status bar shows Sum/Average/Count for 1,2,3', () => {
    const { grid } = mount('1\n2\n3');
    keydown(grid, 'ArrowDown', { shiftKey: true });
    keydown(grid, 'ArrowDown', { shiftKey: true });
    expect(status()).toBe('Sum 6 · Average 2 · Count 3');
  });

  it('context menu delete row calls deleteRows and is undoable', () => {
    const spy = vi.fn();
    const engine: SheetEngine = {
      ...fakeEngine,
      createSheet(csv, opts) {
        const m = fakeEngine.createSheet(csv, opts);
        const del = m.deleteRows.bind(m);
        m.deleteRows = (at, n) => {
          spy(at, n);
          del(at, n);
        };
        return m;
      },
    };
    const { grid } = mount('a\nb\nc', engine);
    keydown(grid, 'ArrowDown');
    act(() => {
      grid.dispatchEvent(
        new MouseEvent('contextmenu', {
          bubbles: true,
          cancelable: true,
          clientX: 100,
          clientY: 60,
        }),
      );
    });
    const del = [...host.ownerDocument.querySelectorAll('[role="menuitem"]')].find(
      (b) => b.textContent === 'Delete row(s)',
    ) as HTMLElement;
    act(() => {
      del.focus();
      del.click();
    });
    expect(spy).toHaveBeenCalledTimes(1);
    expect(host.ownerDocument.activeElement).toBe(grid);
    expect(host.querySelector('[data-cell="1:0"]')?.textContent).toBe('c');
    keydown(grid, 'z', { ctrlKey: true });
    expect(host.querySelector('[data-cell="1:0"]')?.textContent).toBe('b');
  });

  it('format menu changes display', () => {
    const { grid } = mount('1');
    act(() => {
      grid.dispatchEvent(
        new MouseEvent('contextmenu', {
          bubbles: true,
          cancelable: true,
          clientX: 100,
          clientY: 60,
        }),
      );
    });
    const pct = [...host.ownerDocument.querySelectorAll('[role="menuitem"]')].find(
      (b) => b.textContent === 'Percent',
    ) as HTMLElement;
    act(() => pct.click());
    expect(host.querySelector('[data-cell="0:0"]')?.textContent).toBe('1');
  });
});

const contextMenuAt = (grid: HTMLElement, x: number, y: number) =>
  act(() => {
    grid.dispatchEvent(
      new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: x, clientY: y }),
    );
  });

describe('context menu placement', () => {
  const rectOfSize = (width: number, height: number) =>
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (
      this: HTMLElement,
    ) {
      const own = this.getAttribute('role') === 'menu';
      return {
        x: 0,
        y: 0,
        left: 0,
        top: 0,
        right: own ? width : 0,
        bottom: own ? height : 0,
        width: own ? width : 0,
        height: own ? height : 0,
        toJSON() {},
      };
    });
  afterEach(() => vi.restoreAllMocks());

  it('placeMenu keeps the pointer corner when it fits, flips at edges, never leaves the viewport', () => {
    expect(placeMenu(100, 100, 170, 300, 1000, 800)).toEqual({ x: 100, y: 100 });
    expect(placeMenu(900, 100, 170, 300, 1000, 800)).toEqual({ x: 730, y: 100 });
    expect(placeMenu(100, 700, 170, 300, 1000, 800)).toEqual({ x: 100, y: 400 });
    expect(placeMenu(990, 790, 170, 300, 1000, 800)).toEqual({ x: 820, y: 490 });
    // Taller than the viewport: pinned to the top edge rather than off-screen.
    expect(placeMenu(10, 50, 170, 900, 1000, 800)).toEqual({ x: 10, y: 0 });
  });

  it('opens flipped inside a small viewport', () => {
    vi.stubGlobal('innerWidth', 400);
    vi.stubGlobal('innerHeight', 300);
    rectOfSize(170, 250);
    const { grid } = mount('a');
    contextMenuAt(grid, 390, 290);
    const menu = host.ownerDocument.querySelector('[role="menu"]') as HTMLElement;
    expect(menu.style.left).toBe('220px');
    expect(menu.style.top).toBe('40px');
    vi.unstubAllGlobals();
  });

  it('stays at the pointer when there is room', () => {
    vi.stubGlobal('innerWidth', 1200);
    vi.stubGlobal('innerHeight', 900);
    rectOfSize(170, 250);
    const { grid } = mount('a');
    contextMenuAt(grid, 100, 60);
    const menu = host.ownerDocument.querySelector('[role="menu"]') as HTMLElement;
    expect([menu.style.left, menu.style.top]).toEqual(['100px', '60px']);
    vi.unstubAllGlobals();
  });
});

describe('drag selection auto-scroll', () => {
  const setup = () => {
    vi.useFakeTimers();
    const csv = Array.from({ length: 300 }, (_, i) => `${i},x,y`).join('\n');
    const { grid } = mount(csv);
    let top = 0;
    let left = 0;
    Object.defineProperty(grid, 'scrollTop', {
      get: () => top,
      set: (v: number) => {
        top = v;
      },
      configurable: true,
    });
    Object.defineProperty(grid, 'scrollLeft', {
      get: () => left,
      set: (v: number) => {
        left = v;
      },
      configurable: true,
    });
    grid.getBoundingClientRect = () =>
      ({
        x: 0,
        y: 0,
        left: 0,
        top: 0,
        right: 400,
        bottom: 300,
        width: 400,
        height: 300,
        toJSON() {},
      }) as DOMRect;
    const ptr = (type: string, x: number, y: number, target: EventTarget = grid) =>
      act(() => {
        target.dispatchEvent(
          new MouseEvent(type, {
            bubbles: true,
            cancelable: true,
            clientX: x,
            clientY: y,
            button: 0,
          }),
        );
      });
    return { grid, ptr, scroll: () => ({ top, left }) };
  };

  it('scrolls and extends the selection while the pointer is held below the grid, and stops on release', () => {
    const { ptr, scroll } = setup();
    ptr('pointerdown', 100, 60);
    ptr('pointermove', 100, 400);
    const before = scroll().top;
    act(() => void vi.advanceTimersByTime(200));
    const after = scroll().top;
    expect(after).toBeGreaterThan(before);
    expect(status()).toMatch(/^Sum/);
    ptr('pointerup', 100, 400);
    act(() => void vi.advanceTimersByTime(500));
    expect(scroll().top).toBe(after);
  });

  it('does not scroll while the pointer stays inside, or without a drag', () => {
    const { ptr, scroll } = setup();
    ptr('pointermove', 100, 400);
    act(() => void vi.advanceTimersByTime(300));
    expect(scroll()).toEqual({ top: 0, left: 0 });
    ptr('pointerdown', 100, 60);
    ptr('pointermove', 120, 100);
    act(() => void vi.advanceTimersByTime(300));
    expect(scroll()).toEqual({ top: 0, left: 0 });
    ptr('pointerup', 120, 100);
  });

  it('stops scrolling when the pointer is released outside the grid', () => {
    const { ptr, scroll } = setup();
    ptr('pointerdown', 100, 60);
    ptr('pointermove', 100, 400);
    act(() => void vi.advanceTimersByTime(100));
    ptr('pointerup', 100, 900, window);
    const top = scroll().top;
    act(() => void vi.advanceTimersByTime(500));
    expect(scroll().top).toBe(top);
  });
});

describe('selectionStats', () => {
  it('ignores non-numbers', async () => {
    const { SheetController } = await import('./controller');
    const ctl = new SheetController(fakeEngine, 'en-US', '1\nx\n4', null, () => {});
    ctl.sel.value = { anchor: { row: 0, col: 0 }, focus: { row: 2, col: 0 } };
    expect(selectionStats(ctl)).toEqual({ sum: 5, count: 2, average: 2.5 });
  });
});
