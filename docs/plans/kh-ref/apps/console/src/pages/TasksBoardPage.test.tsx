import { render } from 'preact';
import { act } from 'preact/test-utils';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const store = vi.hoisted(() => ({
  saveFile: vi.fn(async () => {}),
  createFile: vi.fn(async () => {}),
  updateFileContent: vi.fn(),
  ensureFresh: vi.fn(),
  loadTree: vi.fn(),
}));
const INBOX = 'kh/inbox.todos.md';
const WORK = 'kh/work.todos.md';
const blob = (path: string) => ({ path, type: 'blob', sha: 's', url: '' });
vi.mock('@kaihuman/core', async () => {
  const { signal } = await import('@preact/signals');
  return {
    githubFileStore: {
      ...store,
      tree: signal([blob(INBOX), blob(WORK)]),
      openFiles: signal({
        [INBOX]: { content: '- [ ] Read https://example.com/a #home\n  ::due:: 2026-11-01\n' },
        [WORK]: {
          content:
            '- [ ] Standup\n  ::due:: 2026-11-12T15:00 ::repeat:: daily\n- [ ] Later\n  ::due:: 2026-12-20\n',
        },
      }),
      appFolder: signal('kh'),
    },
  };
});
vi.mock('@kaihuman/ui', () => ({ StatusBar: () => <div /> }));
vi.mock('preact-router', () => ({ route: vi.fn() }));

const { TasksBoardPage } = await import('./TasksBoardPage');
const core = (await import('@kaihuman/core')) as unknown as {
  githubFileStore: {
    tree: { value: unknown[] };
    openFiles: { value: Record<string, { content: string }> };
  };
};

let host: HTMLDivElement;
const button = (label: string) =>
  [...host.querySelectorAll('nav button')].find((b) => b.textContent?.startsWith(label)) as
    | HTMLButtonElement
    | undefined;

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'] });
  vi.setSystemTime(new Date('2026-11-12T12:00:00'));
  vi.clearAllMocks();
  host = document.createElement('div');
  document.body.appendChild(host);
  act(() => render(<TasksBoardPage />, host));
});
afterEach(() => {
  act(() => render(null, host));
  host.remove();
  vi.useRealTimers();
});

describe('TasksBoardPage', () => {
  it('shows smart lists, lists and tags with open counts', () => {
    expect(button('Today')?.textContent).toBe('Today2');
    expect(button('Next 7 Days')?.textContent).toBe('Next 7 Days2');
    expect(button('Inbox')?.textContent).toBe('Inbox1');
    expect(button('work')?.textContent).toBe('work2');
    expect(button('home')?.textContent).toBe('home1');
    expect(button('Completed')).toBeTruthy();
    expect(host.textContent).not.toContain('Trash');
  });

  it('renders Today rows with list, repeat, due time, overdue in red and links', () => {
    expect(host.querySelector('h1')?.textContent).toBe('Today');
    const rows = [...host.querySelectorAll('li')];
    expect(rows.map((r) => r.textContent)).toEqual([
      'Read https://example.com/aInboxNov 1',
      'Standupwork15:00',
    ]);
    expect(rows[0]?.querySelector('a')?.getAttribute('href')).toBe('https://example.com/a');
    expect(rows[0]?.querySelector('[data-overdue]')).toBeTruthy();
    expect(rows[1]?.querySelector('[aria-label="Repeats"]')).toBeTruthy();
    expect(host.querySelector('input[type="text"]')?.getAttribute('placeholder')).toBe(
      'Add task to "Inbox"',
    );
  });

  it('completes a todo from its checkbox', () => {
    const box = host.querySelector('li input[type="checkbox"]') as HTMLInputElement;
    act(() => box.click());
    expect(store.updateFileContent).toHaveBeenCalledWith(
      INBOX,
      expect.stringContaining('- [x] Read'),
    );
    expect(store.saveFile).toHaveBeenCalledWith(INBOX);
  });

  it('reschedules a task from the quick menu, keeping its time of day', () => {
    const open = (label: string) =>
      act(() => (host.querySelector(`[aria-label="Reschedule ${label}"]`) as HTMLElement).click());
    open('Standup');
    const items = [...host.querySelectorAll('[role="menuitem"]')].map((b) => b.textContent);
    expect(items).toEqual([
      'Today',
      'Tomorrow',
      'Next Saturday',
      'Next Monday',
      '+2 weeks',
      '+4 weeks',
      '+12 weeks',
      'No date',
    ]);
    act(() => (host.querySelectorAll('[role="menuitem"]')[2] as HTMLElement).click());
    expect(store.updateFileContent).toHaveBeenCalledWith(
      WORK,
      expect.stringContaining('::due:: 2026-11-14T15:00'),
    );
    expect(host.querySelector('[role="menu"]')).toBeNull();
  });

  it('clears the due date with "No date"', () => {
    act(() => (host.querySelector('[aria-label="Reschedule Standup"]') as HTMLElement).click());
    const items = [...host.querySelectorAll('[role="menuitem"]')];
    act(() => (items[7] as HTMLElement).click());
    const written = store.updateFileContent.mock.calls.at(-1)?.[1] as string;
    expect(written).toContain('- [ ] Standup\n::updated::');
    expect(written).not.toContain('T15:00');
  });

  it('reschedules to a custom date, date only when no time, and closes on Escape', () => {
    const btn = host.querySelector('[aria-label^="Reschedule Read"]') as HTMLElement;
    act(() => btn.click());
    const date = host.querySelector('input[aria-label="Custom due date"]') as HTMLInputElement;
    act(() => {
      date.value = '2026-12-25';
      date.dispatchEvent(new Event('change', { bubbles: true }));
    });
    expect(store.updateFileContent).toHaveBeenCalledWith(
      INBOX,
      expect.stringContaining('::due:: 2026-12-25\n'),
    );
    act(() => btn.click());
    expect(host.querySelector('[role="menu"]')).toBeTruthy();
    act(() => {
      btn.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    });
    expect(host.querySelector('[role="menu"]')).toBeNull();
  });

  it('switches to a list and adds tasks to it', () => {
    act(() => button('work')?.click());
    expect(host.querySelector('h1')?.textContent).toBe('work');
    const input = host.querySelector('input[type="text"]') as HTMLInputElement;
    expect(input.placeholder).toBe('Add task to "work"');
    act(() => {
      input.value = 'New one';
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    act(() => {
      input.form?.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    });
    expect(store.updateFileContent).toHaveBeenCalledWith(WORK, expect.stringContaining('New one'));
  });

  it('sets a due date when creating a task via the shared menu', () => {
    act(() => button('work')?.click());
    const input = host.querySelector('input[type="text"]') as HTMLInputElement;
    act(() => {
      input.value = 'Dated one';
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    const trigger = host.querySelector('[aria-label="New task due date"]') as HTMLElement;
    act(() => trigger.click());
    const items = [...host.querySelectorAll('[role="menuitem"]')].map((b) => b.textContent);
    expect(items).toEqual([
      'Today',
      'Tomorrow',
      'Next Saturday',
      'Next Monday',
      '+2 weeks',
      '+4 weeks',
      '+12 weeks',
      'No date',
    ]);
    const date = host.querySelector('input[aria-label="Custom due date"]') as HTMLInputElement;
    act(() => {
      date.value = '2026-12-01';
      date.dispatchEvent(new Event('change', { bubbles: true }));
    });
    expect(trigger.textContent).toContain('2026-12-01');
    act(() => {
      input.form?.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    });
    expect(store.updateFileContent).toHaveBeenCalledWith(
      WORK,
      expect.stringMatching(/Dated one[\s\S]*::due:: 2026-12-01/),
    );
    expect(trigger.textContent).toBe('');
  });

  it('positions the popover fixed, opening rightwards and clamped inside the viewport', () => {
    const rect = (r: Partial<DOMRect>) => () =>
      ({ left: 0, top: 0, right: 0, bottom: 0, ...r }) as DOMRect;
    const spy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect');
    spy.mockImplementation(function (this: HTMLElement) {
      return this.getAttribute('role') === 'menu'
        ? rect({ width: 200, height: 150 })()
        : rect({ left: window.innerWidth - 20, top: 100, bottom: 120 })();
    });
    act(() => (host.querySelector('[aria-label="Reschedule Standup"]') as HTMLElement).click());
    const menu = host.querySelector('[role="menu"]') as HTMLElement;
    expect(menu.className).toContain('fixed');
    expect(Number.parseFloat(menu.style.left)).toBe(window.innerWidth - 8 - 200);
    expect(menu.style.top).toBe('124px');
    spy.mockRestore();
  });

  it('opens the sidebar behind the header icon at mobile width', () => {
    expect(host.querySelectorAll('nav').length).toBe(1);
    act(() => (host.querySelector('[aria-label="Show lists"]') as HTMLButtonElement).click());
    expect(host.querySelectorAll('nav').length).toBe(2);
    act(() => (host.querySelector('[aria-label="Close lists"]') as HTMLButtonElement).click());
    expect(host.querySelectorAll('nav').length).toBe(1);
  });

  it('lists todos left in the legacy .lifeos folder (e.g. while its migration is pending)', () => {
    const LEGACY = '.lifeos/ticktick.todos.md';
    const fs = core.githubFileStore;
    const [tree, files] = [fs.tree.value, fs.openFiles.value];
    act(() => {
      fs.tree.value = [...tree, blob(LEGACY)];
      fs.openFiles.value = { ...files, [LEGACY]: { content: '- [ ] Imported\n' } };
    });
    try {
      expect(button('ticktick')?.textContent).toBe('ticktick1');
      act(() => button('ticktick')?.click());
      expect(host.textContent).toContain('Imported');
    } finally {
      fs.tree.value = tree;
      fs.openFiles.value = files;
    }
  });

  it('searches all lists regardless of view, and empty term restores the view', () => {
    const input = host.querySelector('input[type="search"]') as HTMLInputElement;
    const type = (v: string) =>
      act(() => {
        input.value = v;
        input.dispatchEvent(new Event('input', { bubbles: true }));
      });
    type('LATER');
    expect([...host.querySelectorAll('li')].map((r) => r.textContent)).toEqual(['LaterworkDec 20']);
    type('#nope');
    expect(host.querySelectorAll('li')).toHaveLength(0);
    type('');
    expect(host.querySelectorAll('li')).toHaveLength(2);
  });

  describe('inline edit', () => {
    const textOf = (label: string) =>
      [...host.querySelectorAll('li span.truncate')].find((s) =>
        s.textContent?.startsWith(label),
      ) as HTMLElement;
    const editor = () =>
      host.querySelector('input[aria-label="Edit task text"]') as HTMLInputElement;
    const key = (el: Element, k: string) =>
      act(() => {
        el.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true }));
      });
    const type = (v: string) =>
      act(() => {
        editor().value = v;
      });

    it('saves on Enter', () => {
      act(() => {
        textOf('Standup').click();
      });
      type('Standup moved');
      key(editor(), 'Enter');
      expect(store.updateFileContent).toHaveBeenCalledWith(
        WORK,
        expect.stringContaining('Standup moved'),
      );
      expect(editor()).toBeNull();
    });

    it('saves on blur', () => {
      act(() => {
        textOf('Standup').click();
      });
      type('Blurred');
      act(() => {
        editor().dispatchEvent(new FocusEvent('blur'));
      });
      expect(store.updateFileContent).toHaveBeenCalledWith(
        WORK,
        expect.stringContaining('Blurred'),
      );
    });

    it('cancels on Escape and ignores empty text', () => {
      act(() => {
        textOf('Standup').click();
      });
      type('Nope');
      key(editor(), 'Escape');
      act(() => {
        textOf('Standup').click();
      });
      type('   ');
      key(editor(), 'Enter');
      expect(store.updateFileContent).not.toHaveBeenCalled();
    });

    it('opens from Enter/F2 on the row but not when clicking a link', () => {
      act(() => {
        (host.querySelector('a') as HTMLElement).click();
      });
      expect(editor()).toBeNull();
      key(host.querySelectorAll('li')[1] as Element, 'F2');
      expect(editor().value).toBe('Standup');
    });
  });
});
