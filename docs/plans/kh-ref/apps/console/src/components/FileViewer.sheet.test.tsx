import { render } from 'preact';
import { act } from 'preact/test-utils';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const hoisted = vi.hoisted(async () => {
  // A real signal, like the store's, so SheetFileView re-renders when its file changes.
  const { signal } = await import('@preact/signals');
  const files = signal<Record<string, { content: string }>>({});
  return {
    files,
    tree: [] as { path: string }[],
    store: {
      openFile: vi.fn(async (_p: string) => {}),
      updateFileContent: vi.fn(),
      saveFile: vi.fn(async () => {}),
      createFile: vi.fn(async () => {}),
      tree: { peek: () => [] as { path: string }[] },
      openFiles: files,
    },
    wrapperSave: vi.fn(),
  };
});
vi.mock('@kaihuman/core', async () => ({
  Logger: class {
    debug() {}
    error() {}
  },
  githubFileStore: (await hoisted).store,
}));
vi.mock('@kaihuman/ui', () => ({
  // Stands in for the real wrapper: decrypts to a fixed CSV and passes its save handler down.
  EncryptedTileWrapper: ({
    children,
  }: {
    children: (c: string, s: (v: string) => void) => unknown;
  }) => children('a,b\n1,2', h.wrapperSave),
}));
vi.mock('./editor/CodeMirrorEditor', () => ({
  CodeMirrorEditor: () => <div data-testid="editor" />,
}));

const h = await hoisted;
const { FileViewer } = await import('./FileViewer');

let host: HTMLDivElement;
const grid = () => host.querySelector('[data-testid="sheet-grid"]') as HTMLElement | null;
const sleep = (ms: number) => act(() => new Promise<void>((r) => setTimeout(r, ms)));
// The sheet is a lazy chunk, so wait for it to resolve.
const mount = async (el: preact.VNode) => {
  act(() => render(el, host));
  for (let i = 0; i < 100 && !grid(); i++) await sleep(20);
};
const flushSave = () => sleep(1100); // the controller debounces saves
const press = (el: Element | null, k: string) =>
  act(() => {
    el?.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true }));
  });
const typeAndCommit = (text: string) => {
  press(grid(), text);
  press(host.querySelector('input[aria-label="Cell editor"]'), 'Enter');
};

beforeEach(() => {
  for (const f of Object.values(h.store)) if (vi.isMockFunction(f)) f.mockClear();
  h.wrapperSave.mockClear();
  h.store.tree.peek = () => [];
  h.files.value = {};
  host = document.createElement('div');
  document.body.appendChild(host);
});
afterEach(() => {
  act(() => render(null, host));
  host.remove();
});

describe('FileViewer sheets', () => {
  it('renders the grid for x.sheet.csv and loads the sidecar when it exists', async () => {
    h.store.tree.peek = () => [{ path: 'x.sheet.json' }];
    h.files.value = {
      'x.sheet.csv': { content: 'a,b\n1,2' },
      'x.sheet.json': { content: '{"v":1}' },
    };
    await mount(<FileViewer path="x.sheet.csv" />);
    expect(grid()).not.toBeNull();
    expect(h.store.openFile).toHaveBeenCalledWith('x.sheet.json');
  });

  it('treats a missing sidecar as no meta and does not try to open it', async () => {
    h.files.value = { 'X.SHEET.CSV': { content: 'a,b' } };
    await mount(<FileViewer path="X.SHEET.CSV" />);
    expect(grid()).not.toBeNull();
    expect(h.store.openFile).not.toHaveBeenCalledWith('X.SHEET.json');
  });

  it('saves a plain sheet through the file store (no sidecar without meta)', async () => {
    h.files.value = { 'x.sheet.csv': { content: 'a,b' } };
    await mount(<FileViewer path="x.sheet.csv" />);
    typeAndCommit('5');
    await flushSave();
    expect(h.store.updateFileContent).toHaveBeenCalledWith(
      'x.sheet.csv',
      expect.stringContaining('5'),
    );
    expect(h.store.saveFile).toHaveBeenCalledWith('x.sheet.csv');
    expect(h.store.createFile).not.toHaveBeenCalled();
  });

  it('saves a decrypted .sheet.csv.enc only through onSaveOverride, never a sidecar', async () => {
    const onSave = vi.fn();
    await mount(
      <FileViewer path="x.sheet.csv.enc" contentOverride={'a,b\n1,2'} onSaveOverride={onSave} />,
    );
    expect(grid()).not.toBeNull();
    typeAndCommit('5');
    await flushSave();
    expect(onSave).toHaveBeenCalled();
    expect(onSave.mock.calls[0]?.[0]).toContain('5');
    expect(h.store.updateFileContent).not.toHaveBeenCalled();
    expect(h.store.createFile).not.toHaveBeenCalled();
    expect(h.store.saveFile).not.toHaveBeenCalled();
    expect(h.store.openFile).not.toHaveBeenCalled();
  });

  it('uses the wrapper save for an encrypted file opened without an override', async () => {
    await mount(<FileViewer path="x.sheet.csv.enc" />);
    typeAndCommit('7');
    await flushSave();
    expect(h.wrapperSave).toHaveBeenCalled();
    expect(h.store.createFile).not.toHaveBeenCalled();
    expect(h.store.updateFileContent).not.toHaveBeenCalled();
  });

  it('treats an upper-case .ENC sheet path as encrypted', async () => {
    await mount(<FileViewer path="x.sheet.csv.ENC" />);
    typeAndCommit('7');
    await flushSave();
    expect(h.wrapperSave).toHaveBeenCalled();
    expect(h.store.saveFile).not.toHaveBeenCalled();
  });

  it('resets an existing sidecar when all formats are removed', async () => {
    h.store.tree.peek = () => [{ path: 'x.sheet.json' }];
    h.files.value = {
      'x.sheet.csv': { content: 'a,b\n1,2' },
      'x.sheet.json': { content: '{"version":1,"columns":{"A":{"format":"percent"}}}' },
    };
    await mount(<FileViewer path="x.sheet.csv" />);
    await act(async () => {
      grid()?.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
    });
    const auto = [...document.querySelectorAll('button, [role="menuitem"]')].find(
      (b) => b.textContent === 'Automatic',
    ) as HTMLElement;
    await act(async () => auto.click());
    await flushSave();
    expect(h.store.updateFileContent).toHaveBeenCalledWith(
      'x.sheet.json',
      expect.stringContaining('"columns": {}'),
    );
  });

  it('reloads when the store delivers newer content while the sheet is clean', async () => {
    h.files.value = { 'x.sheet.csv': { content: 'a,b\n1,2' } };
    await mount(<FileViewer path="x.sheet.csv" />);
    expect(host.textContent).not.toContain('777');
    h.files.value = { 'x.sheet.csv': { content: 'a,b\n777,2' } };
    await mount(<FileViewer path="x.sheet.csv" />);
    expect(host.textContent).toContain('777');
  });

  it('does not remount when the store echoes our own save', async () => {
    h.files.value = { 'x.sheet.csv': { content: 'a,b' } };
    await mount(<FileViewer path="x.sheet.csv" />);
    typeAndCommit('5');
    await flushSave();
    const saved = h.store.updateFileContent.mock.calls.at(-1)?.[1] as string;
    const before = grid();
    h.files.value = { 'x.sheet.csv': { content: saved } };
    await mount(<FileViewer path="x.sheet.csv" />);
    expect(grid()).toBe(before);
  });

  it('keeps unsaved user edits when newer content arrives', async () => {
    h.files.value = { 'x.sheet.csv': { content: 'a,b\n1,2' } };
    await mount(<FileViewer path="x.sheet.csv" />);
    typeAndCommit('5');
    const before = grid();
    h.files.value = { 'x.sheet.csv': { content: 'a,b\n777,2' } };
    await mount(<FileViewer path="x.sheet.csv" />);
    expect(grid()).toBe(before);
    expect(host.textContent).not.toContain('777');
  });

  it('reloads when a content override changes while clean', async () => {
    await mount(
      <FileViewer path="x.sheet.csv.enc" contentOverride={'a,b\n1,2'} onSaveOverride={() => {}} />,
    );
    await mount(
      <FileViewer
        path="x.sheet.csv.enc"
        contentOverride={'a,b\n888,2'}
        onSaveOverride={() => {}}
      />,
    );
    expect(host.textContent).toContain('888');
  });

  it('toggles to the source editor', async () => {
    h.files.value = { 'x.sheet.csv': { content: 'a' } };
    await mount(<FileViewer path="x.sheet.csv" />);
    const btn = [...host.querySelectorAll('button')].find((b) => b.textContent === 'View source');
    await act(async () => btn?.click());
    expect(host.querySelector('[data-testid="editor"]')).not.toBeNull();
    expect(grid()).toBeNull();
  });
});
