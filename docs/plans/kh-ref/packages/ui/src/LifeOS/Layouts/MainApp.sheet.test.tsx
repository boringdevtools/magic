// @vitest-environment jsdom
import { render } from 'preact';
import { act } from 'preact/test-utils';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { FocusedTileInternal, type TileDef } from './MainApp';

const host = document.createElement('div');
document.body.appendChild(host);
afterEach(() => render(null, host));

const mount = (tile: Partial<TileDef>) => {
  const renderEditor = vi.fn(() => <div data-testid="editor" />);
  act(() => {
    render(
      <FocusedTileInternal
        tile={{ type: 'FILE', title: String(tile.id), ...tile } as TileDef}
        onClose={() => {}}
        renderEditor={renderEditor}
        initialViewMode="WIDGET"
      />,
      host,
    );
  });
  return renderEditor;
};

// Regression: the focus view's WIDGET mode had no branch for `.sheet.csv` and rendered nothing.
describe('FocusedTile with a spreadsheet', () => {
  it('renders the sheet through renderEditor with the file content in WIDGET mode', () => {
    const onContentChange = vi.fn();
    const renderEditor = mount({
      id: 'data/x.sheet.csv',
      extension: '.sheet.csv',
      rawContent: 'a,b\n',
      onContentChange,
    });
    expect(host.querySelector('[data-testid="editor"]')).not.toBeNull();
    expect(renderEditor).toHaveBeenCalledWith(
      'data/x.sheet.csv',
      undefined,
      'a,b\n',
      onContentChange,
    );
  });

  it('passes the decrypted content and save handler for an unlocked .sheet.csv.enc', () => {
    const handleSave = vi.fn();
    const renderEditor = mount({
      id: 'data/x.sheet.csv.enc',
      extension: '.sheet.csv',
      rawContent: 'secret,1\n',
      onContentChange: handleSave,
      __isDecrypted: true,
    } as Partial<TileDef>);
    expect(renderEditor).toHaveBeenCalledWith(
      'data/x.sheet.csv.enc',
      undefined,
      'secret,1\n',
      handleSave,
    );
  });
});
