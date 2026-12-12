// @vitest-environment jsdom
import { render } from 'preact';
import { act } from 'preact/test-utils';
import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@kaihuman/core', () => ({
  encrypt: vi.fn(),
  Logger: class {
    debug() {}
    info() {}
    warn() {}
    error() {}
  },
  passwordStore: { setPassword: vi.fn() },
}));

const { NewFileWizard } = await import('./NewFileWizard');

const host = document.createElement('div');
document.body.appendChild(host);
afterEach(() => act(() => render(null, host)));

describe('NewFileWizard templates', () => {
  it('offers a Spreadsheet template', () => {
    act(() => render(<NewFileWizard onClose={() => {}} onCreate={() => {}} />, host));
    expect(host.textContent).toContain('Spreadsheet');
    expect(host.textContent).toContain('Grid with formulas');
  });
});
