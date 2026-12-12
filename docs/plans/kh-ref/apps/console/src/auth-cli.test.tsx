import { authStore } from '@kaihuman/core';
import { render } from 'preact';
import { act } from 'preact/test-utils';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { AuthCli } from './pages/AuthCli';

// The built UI package targets React; the default vitest config has no preact/compat alias.
vi.mock('@kaihuman/ui', () => ({
  Button: ({ onClick, label }: { onClick: () => void; label: string }) => (
    <button type="button" onClick={onClick}>
      {label}
    </button>
  ),
}));

const STATE = '0123456789abcdef0123456789abcdef';
let host: HTMLDivElement;
let submit: ReturnType<typeof vi.spyOn>;

const mount = async (search: string) => {
  window.history.replaceState({}, '', `/auth/cli${search}`);
  await act(async () => {
    render(<AuthCli />, host);
  });
};

beforeEach(() => {
  // Setting a token makes the store fetch the profile; keep the network out of it.
  vi.stubGlobal('fetch', () => new Promise(() => {}));
  host = document.createElement('div');
  document.body.append(host);
  authStore.token.value = 'gho_secret';
  authStore.user.value = { login: 'octocat' } as never;
  // The error view's Close button calls window.close(), which would tear jsdom down.
  vi.spyOn(window, 'close').mockImplementation(() => {});
  submit = vi.spyOn(HTMLFormElement.prototype, 'submit').mockImplementation(() => {});
});

afterEach(() => {
  render(null, host);
  host.remove();
  authStore.token.value = null;
  authStore.user.value = null;
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

describe('AuthCli', () => {
  it('posts nothing until the person clicks, and names the port and the account', async () => {
    await mount(`?port=45623&state=${STATE}`);
    expect(document.querySelector('form')).toBeNull();
    expect(host.textContent).toContain('45623');
    expect(host.textContent).toContain('@octocat');

    const button = host.querySelector('button') as HTMLButtonElement;
    await act(async () => {
      button.click();
    });
    expect(submit).toHaveBeenCalledTimes(1);
    expect(document.querySelector('form')?.action).toBe('http://localhost:45623/callback');
  });

  it('shows an error and never posts when state is empty or missing', async () => {
    for (const search of ['?port=45623&state=', '?port=45623']) {
      await mount(search);
      for (const button of host.querySelectorAll('button')) {
        await act(async () => {
          (button as HTMLButtonElement).click();
        });
      }
      expect(document.querySelector('form')).toBeNull();
      expect(host.textContent).toContain('Update the kaihuman CLI');
    }
    expect(submit).not.toHaveBeenCalled();
  });

  it('shows an error and never posts when there is no port', async () => {
    await mount(`?state=${STATE}`);
    for (const button of host.querySelectorAll('button')) {
      await act(async () => {
        (button as HTMLButtonElement).click();
      });
    }
    expect(document.querySelector('form')).toBeNull();
    expect(submit).not.toHaveBeenCalled();
  });
});
