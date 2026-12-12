import { beforeEach, describe, expect, it, vi } from 'vitest';
import { demoMode } from '../demo-mode.js';
import { configureCoreStorage } from '../storage/adapter.js';
import { InMemoryStorageAdapter } from '../storage/memory-adapter.js';
import { AuthStore } from './auth.store.js';

const NOW = 1_700_000_000_000;
/** The session a sign-in redemption gives: an expiring GitHub App token and its refresh token. */
const SIGNED_IN = { accessToken: 'ghu_a', refreshToken: 'ghr_r', expiresIn: 28800 };

let storage: InMemoryStorageAdapter;

beforeEach(() => {
  storage = new InMemoryStorageAdapter();
  configureCoreStorage(storage);
  // The user is persisted, so restoring a session never asks GitHub.
  vi.stubGlobal(
    'fetch',
    vi.fn(async () => new Response('{}', { status: 500 })),
  );
});

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

describe('AuthStore expiring tokens', () => {
  it('keeps the refresh token and expiry from the sign-in across a restart', async () => {
    // Regression: only access_token was kept, so a GitHub App session ended after 8 hours.
    vi.spyOn(Date, 'now').mockReturnValue(NOW);
    const first = new AuthStore();
    await first.ready;
    first.setSession(SIGNED_IN);
    expect(first.token.value).toBe('ghu_a');
    expect(first.refreshToken.value).toBe('ghr_r');
    expect(first.tokenExpiresAt.value).toBe(NOW + 28_800_000);
    await flush();

    const restarted = new AuthStore();
    await restarted.ready;
    expect(restarted.token.value).toBe('ghu_a');
    expect(restarted.refreshToken.value).toBe('ghr_r');
    expect(restarted.tokenExpiresAt.value).toBe(NOW + 28_800_000);
    vi.restoreAllMocks();
  });

  it('saves the rotated refresh token of a renewal', async () => {
    const store = new AuthStore();
    await store.ready;
    store.setSession(SIGNED_IN);
    store.setSession({ accessToken: 'ghu_b', refreshToken: 'ghr_s', expiresIn: 60 }, NOW);
    await flush();

    const restarted = new AuthStore();
    await restarted.ready;
    expect(restarted.token.value).toBe('ghu_b');
    expect(restarted.refreshToken.value).toBe('ghr_s');
    expect(restarted.tokenExpiresAt.value).toBe(NOW + 60_000);
  });

  it('a non-expiring token and logout clear the refresh state', async () => {
    const store = new AuthStore();
    await store.ready;
    store.setSession(SIGNED_IN);
    store.setSession({ accessToken: 'ghp_pat' });
    expect(store.refreshToken.value).toBeNull();
    expect(store.tokenExpiresAt.value).toBeNull();

    store.setSession(SIGNED_IN);
    store.logout();
    await flush();
    expect(store.refreshToken.value).toBeNull();
    expect(await storage.getRecord('auth', 'refresh')).toBeUndefined();
  });
});

describe('AuthStore restore', () => {
  it('restores the session and refresh token that storage could not give at launch', async () => {
    // Regression (iOS): a launch on a locked phone read no token, and nothing read it again.
    storage.setItem('lifeos_gh_token', 'ghu_a');
    await storage.putRecord('auth', 'token', 'ghu_a');
    await storage.putRecord('auth', 'refresh', { refreshToken: 'ghr_r', expiresAt: NOW });

    // The locked launch: reads answer "nothing there" and, like the mobile Keychain driver,
    // deletes of what could not be read are skipped.
    const locked = [
      vi.spyOn(storage, 'getItem').mockReturnValue(null),
      vi.spyOn(storage, 'getRecord').mockResolvedValue(undefined),
      vi.spyOn(storage, 'removeItem').mockReturnValue(undefined),
      vi.spyOn(storage, 'deleteRecord').mockResolvedValue(undefined),
    ];
    const store = new AuthStore();
    await store.ready;
    await flush();
    expect(store.token.value).toBeNull();
    for (const spy of locked) spy.mockRestore();

    expect(await store.restore()).toBe(true);
    expect(store.token.value).toBe('ghu_a');
    expect(store.refreshToken.value).toBe('ghr_r');
    expect(store.tokenExpiresAt.value).toBe(NOW);
    expect(await store.restore()).toBe(false);
  });

  it('does not bring back a session the user signed out of', async () => {
    const store = new AuthStore();
    await store.ready;
    store.setSession({ accessToken: 'ghu_a' });
    await flush();
    store.logout();
    await flush();
    expect(await store.restore()).toBe(false);
    expect(store.token.value).toBeNull();
  });
});

describe('AuthStore profile fetch', () => {
  it('does not log out on a 401 while a refresh token can renew the session', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response('{}', { status: 401 })),
    );
    const store = new AuthStore();
    await store.ready;
    store.setSession(SIGNED_IN);
    await flush();
    expect(store.token.value).toBe('ghu_a');
    expect(store.refreshToken.value).toBe('ghr_r');
  });
});

// After a session is set the store also asks GitHub for the profile; count only redemptions.
const tokenCalls = (spy: { mock: { calls: unknown[][] } }) =>
  spy.mock.calls.filter(([input]) => String(input).endsWith('/token'));

describe('AuthStore web callback (PKCE)', () => {
  const GATEWAY = 'https://auth.example.test/login';
  const VERIFIER = 'v'.repeat(43);

  const signedInAsA = async () => {
    const store = new AuthStore();
    await store.ready;
    store.setSession({ accessToken: 'ghu_A' });
    return store;
  };

  beforeEach(() => {
    vi.stubEnv('VITE_GH_LOGIN', GATEWAY);
    window.sessionStorage.clear();
    window.history.replaceState({}, '', '/');
  });

  it('never takes a session from an access_token in the URL', async () => {
    // Regression (H2): a link carrying an attacker's token signed the victim into that account.
    const store = await signedInAsA();
    window.history.replaceState({}, '', '/?access_token=evil');
    expect(await store.handleCallback()).toBe(false);
    expect(store.token.value).toBe('ghu_A');
    expect(window.location.search).toBe('');
  });

  it('rejects a code when no sign-in was started in this tab', async () => {
    const store = await signedInAsA();
    const fetchSpy = vi.fn(async () => new Response('{}', { status: 500 }));
    vi.stubGlobal('fetch', fetchSpy);
    window.history.replaceState({}, '', '/?code=x');
    expect(await store.handleCallback()).toBe(false);
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(store.token.value).toBe('ghu_A');
    expect(store.signInError.value).toMatch(/Sign in again/);
    expect(window.location.search).toBe('');
  });

  it('redeems a code once, with the verifier of this tab', async () => {
    const store = await signedInAsA();
    const fetchSpy = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
      Response.json({ access_token: 'ghu_B' }),
    );
    vi.stubGlobal('fetch', fetchSpy);
    window.sessionStorage.setItem('kh_pkce_verifier', VERIFIER);
    window.history.replaceState({}, '', '/?code=x');

    expect(await store.handleCallback()).toBe(true);
    expect(tokenCalls(fetchSpy)).toHaveLength(1);
    const [url, init] = fetchSpy.mock.calls[0] ?? [];
    expect(String(url)).toBe('https://auth.example.test/token');
    expect(init?.method).toBe('POST');
    expect(JSON.parse(String(init?.body))).toEqual({ code: 'x', code_verifier: VERIFIER });
    expect(store.token.value).toBe('ghu_B');
    expect(window.sessionStorage.getItem('kh_pkce_verifier')).toBeNull();
    expect(window.location.search).toBe('');

    window.history.replaceState({}, '', '/?code=x');
    expect(await store.handleCallback()).toBe(false);
    expect(tokenCalls(fetchSpy)).toHaveLength(1);
  });

  it('keeps the old session when the worker refuses the code', async () => {
    const store = await signedInAsA();
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => Response.json({ error: 'invalid_grant' }, { status: 400 })),
    );
    window.sessionStorage.setItem('kh_pkce_verifier', VERIFIER);
    window.history.replaceState({}, '', '/?code=x');
    expect(await store.handleCallback()).toBe(false);
    expect(store.token.value).toBe('ghu_A');
  });

  it('login() keeps a verifier in this tab and sends only its challenge', async () => {
    const store = new AuthStore();
    await store.ready;
    const assign = vi.fn();
    vi.stubGlobal('location', {
      ...window.location,
      set href(value: string) {
        assign(value);
      },
    });
    await store.login();
    vi.unstubAllGlobals();
    const verifier = window.sessionStorage.getItem('kh_pkce_verifier');
    expect(verifier).toMatch(/^[A-Za-z0-9_-]{43}$/);
    const target = new URL(assign.mock.calls[0]?.[0]);
    expect(`${target.origin}${target.pathname}`).toBe(GATEWAY);
    expect(target.searchParams.get('code_challenge')).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(target.search).not.toContain(verifier);
  });
});

describe('AuthStore native callback (PKCE)', () => {
  beforeEach(() => vi.stubEnv('VITE_GH_LOGIN', 'https://auth.example.test/login'));

  it('redeems a deep-link code with the verifier the caller kept, and ignores URL tokens', async () => {
    const store = new AuthStore();
    await store.ready;
    const fetchSpy = vi.fn(async () => Response.json({ access_token: 'ghu_N' }));
    vi.stubGlobal('fetch', fetchSpy);
    expect(
      await store.redeemCallbackUrl('kaihuman://auth/callback?access_token=evil', 'v'.repeat(43)),
    ).toBe(false);
    expect(await store.redeemCallbackUrl('kaihuman://auth/callback?code=x', null)).toBe(false);
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(await store.redeemCallbackUrl('kaihuman://auth/callback?code=x', 'v'.repeat(43))).toBe(
      true,
    );
    expect(tokenCalls(fetchSpy)).toHaveLength(1);
    expect(store.token.value).toBe('ghu_N');
  });
  it('redeems at the token endpoint the native caller names when VITE_GH_LOGIN is unset', async () => {
    // The mobile bundle has no Vite env; it knows the worker from its own config.
    vi.stubEnv('VITE_GH_LOGIN', '');
    const store = new AuthStore();
    await store.ready;
    const fetchSpy = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
      Response.json({ access_token: 'ghu_M' }),
    );
    vi.stubGlobal('fetch', fetchSpy);
    expect(
      await store.redeemCallbackUrl(
        'kaihuman://auth/callback?code=x',
        'v'.repeat(43),
        'https://auth.mobile.test/token',
      ),
    ).toBe(true);
    expect(String(tokenCalls(fetchSpy)[0]?.[0])).toBe('https://auth.mobile.test/token');
    expect(store.token.value).toBe('ghu_M');
  });

  it('has no path that takes a session from a URL token', () => {
    expect('handleCallbackUrl' in AuthStore.prototype).toBe(false);
  });
});

describe('AuthStore logout revokes the token (N11)', () => {
  const logoutCalls = (spy: ReturnType<typeof vi.fn>) =>
    spy.mock.calls.filter((c) => String(c[0]).endsWith('/logout'));

  beforeEach(() => vi.stubEnv('VITE_GH_LOGIN', 'https://auth.example.test/login?x=1'));

  it('makes one keepalive request and still signs out when fetch rejects', async () => {
    const fetchSpy = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) => {
      throw new TypeError('offline');
    });
    vi.stubGlobal('fetch', fetchSpy);
    const store = new AuthStore();
    await store.ready;
    store.setSession({ accessToken: 'gho_secret' });

    expect(() => store.logout()).not.toThrow();

    expect(store.token.value).toBeNull();
    const calls = logoutCalls(fetchSpy);
    expect(calls).toHaveLength(1);
    expect(String(calls[0]?.[0])).toBe('https://auth.example.test/logout');
    const init = calls[0]?.[1] as RequestInit;
    expect(init.method).toBe('POST');
    expect(init.keepalive).toBe(true);
    expect(JSON.parse(String(init.body))).toEqual({ access_token: 'gho_secret' });
    await flush();
  });

  it('uses the endpoint the native caller names', async () => {
    vi.stubEnv('VITE_GH_LOGIN', '');
    const fetchSpy = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
      Response.json({}),
    );
    vi.stubGlobal('fetch', fetchSpy);
    const store = new AuthStore();
    await store.ready;
    store.setSession({ accessToken: 'ghu_x' });
    store.logout('https://auth.mobile.test/logout');
    expect(String(logoutCalls(fetchSpy)[0]?.[0])).toBe('https://auth.mobile.test/logout');
  });

  it('does not send a personal access token', async () => {
    const fetchSpy = vi.fn(async (_input: RequestInfo | URL) => Response.json({}));
    vi.stubGlobal('fetch', fetchSpy);
    const store = new AuthStore();
    await store.ready;
    store.setSession({ accessToken: 'ghp_pat' });
    store.logout();
    expect(logoutCalls(fetchSpy)).toHaveLength(0);
    expect(store.token.value).toBeNull();
  });

  it('does not send in demo mode', async () => {
    const fetchSpy = vi.fn(async (_input: RequestInfo | URL) => Response.json({}));
    vi.stubGlobal('fetch', fetchSpy);
    const store = new AuthStore();
    await store.ready;
    demoMode.value = true;
    store.setSession({ accessToken: 'gho_demo' });
    store.logout();
    demoMode.value = false;
    expect(logoutCalls(fetchSpy)).toHaveLength(0);
  });
});
