/// <reference types="vite/client" />
import { batch, computed, effect, signal } from '@preact/signals';
import { z } from 'zod';
import { demoMode } from '../demo-mode.js';
import { viteEnv } from '../env.js';
import { Logger } from '../logger.js';
import { getCoreStorage } from '../storage/adapter.js';
import { challengeOf, createVerifier } from './pkce.js';

const logger = new Logger('AuthStore');

const GithubProfileSchema = z.object({
  id: z.number(),
  login: z.string(),
  name: z.string().nullable(),
  avatar_url: z.string(),
});

export type GithubProfile = z.infer<typeof GithubProfileSchema>;

const STORAGE_KEY_TOKEN = 'lifeos_gh_token';
const REFRESH_RECORD = 'refresh';
// sessionStorage is per tab, so a code is only redeemed by the tab that started the sign-in.
const PKCE_VERIFIER_KEY = 'kh_pkce_verifier';
const SIGN_IN_ELSEWHERE = 'Sign-in did not start in this tab. Sign in again.';

/** What the auth-worker's `POST /token` answers on success. */
const TokenResponseSchema = z.object({
  access_token: z.string().min(1),
  refresh_token: z.string().optional(),
  expires_in: z.number().optional(),
});

/** Expiring GitHub App user tokens: the access token lasts hours, the refresh token months. */
interface RefreshRecord {
  refreshToken: string;
  /** Epoch ms when the access token expires; null when GitHub did not say. */
  expiresAt: number | null;
}

/** A sign-in or refresh result. Without `refreshToken` the token is treated as non-expiring. */
export interface AuthSession {
  accessToken: string;
  refreshToken?: string | null;
  /** Seconds until `accessToken` expires, as GitHub's `expires_in`. */
  expiresIn?: number | null;
}

export class AuthStore {
  // Signals
  token = signal<string | null>(getCoreStorage().getItem(STORAGE_KEY_TOKEN));
  user = signal<GithubProfile | null>(null);
  /** Present only for expiring tokens; rotated on every refresh, so always persist the latest. */
  refreshToken = signal<string | null>(null);
  /** Epoch ms when `token` expires, or null when it does not (OAuth app tokens, PATs). */
  tokenExpiresAt = signal<number | null>(null);
  isAuthenticated = computed(() => !!this.token.value);
  /** Why the last sign-in callback was refused, for the login page to show; null when none was. */
  signInError = signal<string | null>(null);
  /** Resolves once persisted auth state (token, profile, refresh token) has been restored. */
  readonly ready: Promise<void>;

  constructor() {
    this.ready = this.init();
  }

  private async init() {
    const db = getCoreStorage();

    // Check for explicit logout flag
    const loggedOut = getCoreStorage().getItem('lifeos_logged_out');

    if (loggedOut) {
      // We were explicitly logged out, so ignore any token in DB to prevent zombie sessions
      await db.deleteRecord('auth', 'token');
      await db.deleteRecord('auth', 'user');
      await db.deleteRecord('auth', REFRESH_RECORD);
      // We can clear the flag now, or keep it. Clearing it is safe as we've nuked the DB token.
      getCoreStorage().removeItem('lifeos_logged_out');

      // Clear legacy
      getCoreStorage().removeItem(STORAGE_KEY_TOKEN);
    } else {
      const token = await db.getRecord<string>('auth', 'token');
      const user = await db.getRecord<GithubProfile>('auth', 'user');
      const refresh = await db.getRecord<RefreshRecord>('auth', REFRESH_RECORD);

      // Only restore from DB if a sign-in callback hasn't already set a fresh token:
      // a non-null token here is fresher than the DB.
      if (token && !this.token.value) this.token.value = token;
      if (user) this.user.value = user;
      // The refresh token belongs to the persisted access token; a fresher callback token owns its own.
      const persisted = token ?? getCoreStorage().getItem(STORAGE_KEY_TOKEN);
      if (refresh?.refreshToken && persisted && this.token.value === persisted) {
        this.refreshToken.value = refresh.refreshToken;
        this.tokenExpiresAt.value = refresh.expiresAt ?? null;
      }

      // Fallback to localStorage if DB empty (migration path)
      if (!this.token.value && getCoreStorage().getItem(STORAGE_KEY_TOKEN)) {
        this.token.value = getCoreStorage().getItem(STORAGE_KEY_TOKEN);
      }
    }

    // Persist token to DB on change
    effect(() => {
      const saveToken = async () => {
        // Demo sessions are ephemeral — never persist the fake token.
        if (demoMode.value) return;
        const db = getCoreStorage();
        if (this.token.value) {
          // Keep localStorage as backup/sync for now, but primary source is DB for local-first
          getCoreStorage().setItem(STORAGE_KEY_TOKEN, this.token.value);
          await db.putRecord('auth', 'token', this.token.value);
        } else {
          getCoreStorage().removeItem(STORAGE_KEY_TOKEN);
          await db.deleteRecord('auth', 'token');
        }
      };
      saveToken();
    });

    // Without the refresh token an expiring session ends hours after sign-in.
    effect(() => {
      const refreshToken = this.refreshToken.value;
      const expiresAt = this.tokenExpiresAt.value;
      if (demoMode.value) return;
      const db = getCoreStorage();
      void (
        refreshToken
          ? db.putRecord('auth', REFRESH_RECORD, {
              refreshToken,
              expiresAt,
            } satisfies RefreshRecord)
          : db.deleteRecord('auth', REFRESH_RECORD)
      ).catch((err: unknown) => logger.error('Failed to persist refresh token:', err));
    });

    // Fetch user if token exists but user is missing (restore session)
    effect(() => {
      if (this.token.value && !this.user.value) {
        this.fetchUser();
      }
    });

    // Persist user profile
    effect(() => {
      const saveUser = async () => {
        if (demoMode.value) return;
        const db = getCoreStorage();
        if (this.user.value) {
          await db.putRecord('auth', 'user', this.user.value);
        } else {
          await db.deleteRecord('auth', 'user');
        }
      };
      saveUser();
    });
  }

  /**
   * Reads the persisted session again when none is loaded. On iOS a background launch while the
   * phone is locked cannot read the Keychain, so the session looks absent until the next unlock.
   * True when a session was restored.
   */
  async restore(): Promise<boolean> {
    await this.ready;
    if (this.token.value) return false;
    const db = getCoreStorage();
    if (db.getItem('lifeos_logged_out')) return false;
    const token =
      (await db.getRecord<string>('auth', 'token')) ?? db.getItem(STORAGE_KEY_TOKEN) ?? null;
    if (!token || this.token.value) return false;
    const refresh = await db.getRecord<RefreshRecord>('auth', REFRESH_RECORD);
    const user = await db.getRecord<GithubProfile>('auth', 'user');
    if (this.token.value) return false;
    batch(() => {
      if (refresh?.refreshToken) {
        this.refreshToken.value = refresh.refreshToken;
        this.tokenExpiresAt.value = refresh.expiresAt ?? null;
      }
      if (user && !this.user.value) this.user.value = user;
      this.token.value = token;
    });
    return true;
  }

  async login(): Promise<void> {
    const gatewayUrl = viteEnv(import.meta).VITE_GH_LOGIN;
    if (!gatewayUrl) {
      logger.error('VITE_GH_LOGIN is not defined');
      return;
    }
    if (typeof window === 'undefined') {
      logger.error('login() requires a browser; open the gateway URL natively');
      return;
    }
    const verifier = createVerifier();
    window.sessionStorage.setItem(PKCE_VERIFIER_KEY, verifier);
    const target = new URL(gatewayUrl);
    target.searchParams.set('code_challenge', await challengeOf(verifier));
    window.location.href = target.toString();
  }

  /**
   * Signs out locally, and asks the auth-worker to revoke the token at GitHub. The request is
   * best effort: it never delays or blocks sign-out. A native bundle has no Vite env, so it names
   * the worker's `/logout` itself.
   */
  logout(logoutUrl?: string) {
    this.revokeToken(logoutUrl);

    // 1. Set explicit logout flag immediately
    getCoreStorage().setItem('lifeos_logged_out', 'true');

    // 2. Immediate sync cleanup to prevent loop if a reload happens
    getCoreStorage().removeItem(STORAGE_KEY_TOKEN);

    // 3. Update state - this triggers the effect to clean DB, and updates UI
    this.token.value = null;
    this.user.value = null;
    this.refreshToken.value = null;
    this.tokenExpiresAt.value = null;

    // 4. Do NOT force reload. ProtectedRoute checks isAuthenticated and will show Login.
  }

  private revokeToken(logoutUrl?: string): void {
    const accessToken = this.token.value;
    // A personal access token is the user's to revoke; the worker's client did not issue it.
    if (demoMode.value || !accessToken || !/^gh[ou]_/.test(accessToken)) return;
    const endpoint = logoutUrl ?? this.workerEndpoint('/logout');
    if (!endpoint) return;
    try {
      fetch(endpoint, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ access_token: accessToken }),
        keepalive: true,
      }).catch((err: unknown) => logger.warn('Token revocation failed:', err));
    } catch (err) {
      logger.warn('Token revocation failed:', err);
    }
  }

  /** Seed an in-memory session for demo mode. Relies on `demoMode` already being
   * true so the persistence effects skip writing the fake credentials. */
  enterDemo(user: GithubProfile) {
    getCoreStorage().removeItem('lifeos_logged_out');
    this.user.value = user;
    this.token.value = 'demo-token';
  }

  /** Clear the in-memory demo session. */
  exitDemo() {
    this.token.value = null;
    this.user.value = null;
  }

  /**
   * Finishes a web sign-in. Only a `code` is accepted, and only in the tab whose `login()` kept the
   * verifier; tokens in the URL are dropped, since anyone can send a link that carries one (H2).
   */
  async handleCallback(): Promise<boolean> {
    if (typeof window === 'undefined') return false;
    const params = new URLSearchParams(window.location.search);
    if (!params.has('access_token') && !params.has('code')) return false;
    // Read and delete before any await, so a second call (another render) cannot redeem again.
    let verifier: string | null = null;
    if (params.has('code')) {
      verifier = window.sessionStorage.getItem(PKCE_VERIFIER_KEY);
      window.sessionStorage.removeItem(PKCE_VERIFIER_KEY);
    }
    window.history.replaceState({}, document.title, window.location.pathname);
    return this.redeemCallbackParams(params, verifier);
  }

  /**
   * Native variant of `handleCallback` for `kaihuman://auth/callback?code=...`. The caller keeps
   * the verifier of the login it started and passes it in. A native bundle has no Vite env, so it
   * names the worker's `/token` itself.
   */
  async redeemCallbackUrl(
    url: string,
    verifier: string | null,
    tokenUrl?: string,
  ): Promise<boolean> {
    let params: URLSearchParams;
    try {
      params = new URL(url).searchParams;
    } catch {
      return false;
    }
    return this.redeemCallbackParams(params, verifier, tokenUrl);
  }

  private async redeemCallbackParams(
    params: URLSearchParams,
    verifier: string | null,
    tokenEndpoint?: string,
  ): Promise<boolean> {
    const code = params.get('code');
    if (!code) return false;
    if (!verifier) {
      this.signInError.value = SIGN_IN_ELSEWHERE;
      return false;
    }
    const tokenUrl = tokenEndpoint ?? this.tokenEndpoint();
    if (!tokenUrl) return false;
    try {
      const res = await fetch(tokenUrl, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ code, code_verifier: verifier }),
      });
      if (!res.ok) {
        logger.error('Sign-in code was refused:', res.status);
        this.signInError.value = 'Sign-in failed. Sign in again.';
        return false;
      }
      const body = TokenResponseSchema.parse(await res.json());
      this.signInError.value = null;
      this.setSession({
        accessToken: body.access_token,
        refreshToken: body.refresh_token ?? null,
        expiresIn: body.expires_in && body.expires_in > 0 ? body.expires_in : null,
      });
      return true;
    } catch (err) {
      logger.error('Sign-in code could not be redeemed:', err);
      this.signInError.value = 'Sign-in failed. Sign in again.';
      return false;
    }
  }

  private tokenEndpoint(): string | null {
    return this.workerEndpoint('/token');
  }

  /** An endpoint of the worker, next to the `/login` that `VITE_GH_LOGIN` names. */
  private workerEndpoint(pathname: string): string | null {
    const gatewayUrl = viteEnv(import.meta).VITE_GH_LOGIN;
    if (!gatewayUrl) {
      logger.error('VITE_GH_LOGIN is not defined');
      return null;
    }
    const url = new URL(gatewayUrl);
    url.pathname = pathname;
    url.search = '';
    url.hash = '';
    return url.toString();
  }

  /** Starts or renews a session; a session without a refresh token clears any earlier one. */
  setSession(session: AuthSession, now: number = Date.now()): void {
    // Clear logout flag on successful login
    getCoreStorage().removeItem('lifeos_logged_out');
    const refreshToken = session.refreshToken || null;
    batch(() => {
      this.refreshToken.value = refreshToken;
      this.tokenExpiresAt.value =
        refreshToken && session.expiresIn ? now + session.expiresIn * 1000 : null;
      this.token.value = session.accessToken;
    });
  }

  private async fetchUser() {
    if (!this.token.value) return;
    if (demoMode.value) return; // demo user is seeded directly, never fetched

    try {
      const res = await fetch('https://api.github.com/user', {
        headers: {
          Authorization: `Bearer ${this.token.value}`,
          Accept: 'application/vnd.github.v3+json',
        },
      });

      if (!res.ok) {
        logger.error('Failed to fetch user:', res.status, res.statusText);
        // An expiring token that ran out is renewed with its refresh token by the app, not ended.
        if (res.status === 401 && !this.refreshToken.value) {
          logger.warn('Token invalid, logging out.');
          this.logout();
        }
        throw new Error('Failed to fetch user');
      }

      const data = await res.json();
      this.user.value = GithubProfileSchema.parse(data);
    } catch (err) {
      logger.error('Auth error:', err);
    }
  }
}

export const authStore = new AuthStore();
