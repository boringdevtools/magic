import { signal } from '@preact/signals';
import { Logger } from '../logger.js';
import { getCoreStorage } from '../storage/adapter.js';
import { githubProfileStore } from './github-profile.store.js';

const logger = new Logger('PasswordStore');

const LS_KEY = 'kaihuman_saved_passwords';
// The key before the October 2026 rename; its entries move to LS_KEY on load.
const OLD_LS_KEY = 'lifosy_saved_passwords';

// Static component of the pre-v2 obfuscation key. Only used to read old entries so they
// can be migrated; nothing is written in this format any more.
const STATIC_KEY = 'lfs-pwstore-2025-k7v9x';

// Record in the IndexedDB `auth` store holding the non-extractable AES-GCM wrapping key.
const WRAP_KEY_RECORD = 'pw-wrap-key';
const V2_PREFIX = 'v2:';

// Build a globally unique storage key: "owner/repo:file/path.enc"
function buildKey(path: string): string {
  const repo = githubProfileStore.currentRepo.value;
  return repo ? `${repo.full_name}:${path}` : path;
}

// Legacy keystream (djb2 mixing). Not secure; kept read-only for migration.
function expandKey(seed: string, length: number): Uint8Array {
  const seedBytes = new TextEncoder().encode(seed);
  const stream = new Uint8Array(length);
  let h = 5381;
  for (let i = 0; i < length; i++) {
    h = (Math.imul(h, 33) ^ (seedBytes[i % seedBytes.length] ?? 0)) | 0;
    stream[i] = (h >>> 0) & 0xff;
  }
  return stream;
}

function deobfuscate(encoded: string, repoFullName: string): string {
  const cipherKey = `${STATIC_KEY}:${repoFullName}`;
  const data = Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0));
  const stream = expandKey(cipherKey, data.length);
  const xored = data.map((b, i) => b ^ (stream[i] ?? 0));
  return new TextDecoder().decode(xored);
}

// The legacy blob did not record its repo; it is the part of the key before the first ':'.
function decodeLegacy(key: string, blob: string): string | undefined {
  const colon = key.indexOf(':');
  const candidates = colon > 0 ? [key.slice(0, colon), 'unknown'] : ['unknown'];
  for (const repo of candidates) {
    try {
      const plain = deobfuscate(blob, repo);
      // No integrity check in the old format: garbage shows up as replacement characters.
      if (plain && !plain.includes('\uFFFD')) return plain;
    } catch {
      // try the next candidate
    }
  }
  return undefined;
}

const b64 = (bytes: Uint8Array) => btoa(String.fromCharCode(...bytes));
const unb64 = (text: string) => Uint8Array.from(atob(text), (c) => c.charCodeAt(0));

const hasWebCrypto = () => typeof crypto !== 'undefined' && !!crypto.subtle;

/** The wrapping key, or undefined when absent (and `create` is false) or unsupported. */
async function loadWrapKey(create: boolean): Promise<CryptoKey | undefined> {
  if (!hasWebCrypto() || typeof CryptoKey === 'undefined') return undefined;
  try {
    const db = getCoreStorage();
    const found = await db.getRecord<unknown>('auth', WRAP_KEY_RECORD);
    if (found instanceof CryptoKey) return found;
    if (!create) return undefined;
    const key = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, false, [
      'encrypt',
      'decrypt',
    ]);
    await db.putRecord('auth', WRAP_KEY_RECORD, key);
    // A JSON-backed store (the phone's Keychain) turns a CryptoKey into `{}`: persist nothing then.
    return (await db.getRecord<unknown>('auth', WRAP_KEY_RECORD)) instanceof CryptoKey
      ? key
      : undefined;
  } catch (e) {
    logger.warn('Wrapping key unavailable:', e);
    return undefined;
  }
}

// The storage key is authenticated, so a blob cannot be moved to another file's entry.
async function wrap(key: CryptoKey, storageKey: string, plaintext: string): Promise<string> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const additionalData = new TextEncoder().encode(storageKey);
  const ct = await crypto.subtle.encrypt(
    { name: 'AES-GCM', iv, additionalData },
    key,
    new TextEncoder().encode(plaintext),
  );
  return `${V2_PREFIX}${b64(iv)}:${b64(new Uint8Array(ct))}`;
}

async function unwrap(key: CryptoKey, storageKey: string, blob: string): Promise<string> {
  const [, iv, ct] = blob.split(':');
  if (!iv || !ct) throw new Error('malformed v2 blob');
  const pt = await crypto.subtle.decrypt(
    { name: 'AES-GCM', iv: unb64(iv), additionalData: new TextEncoder().encode(storageKey) },
    key,
    unb64(ct),
  );
  return new TextDecoder().decode(pt);
}

// In-memory state as a signal so UI components can reactively re-render if a file unlocks
export const unlockedFiles = signal<Record<string, boolean>>({});

const store = {
  // Decrypted passwords for the current session (never persisted)
  inMemoryPasswords: {} as Record<string, string>,

  // Raw blobs loaded from localStorage; v2 entries are decrypted into memory by hydrate()
  _encryptedStored: {} as Record<string, string>,

  // Resolves when every queued persistence step has finished.
  _chain: Promise.resolve() as Promise<unknown>,

  _enqueue<T>(job: () => Promise<T>): Promise<T> {
    const next = this._chain.then(job, job);
    this._chain = next.catch(() => undefined);
    return next;
  },

  /** Resolves once hydration and any pending save have completed. */
  settled(): Promise<void> {
    return this._chain.then(() => undefined);
  },

  loadFromStorage() {
    try {
      const old = getCoreStorage().getItem(OLD_LS_KEY);
      if (old !== null) {
        if (getCoreStorage().getItem(LS_KEY) === null) getCoreStorage().setItem(LS_KEY, old);
        getCoreStorage().removeItem(OLD_LS_KEY);
      }
      const raw = getCoreStorage().getItem(LS_KEY);
      if (raw) {
        const parsed = JSON.parse(raw);
        if (parsed && typeof parsed === 'object') {
          this._encryptedStored = { ...parsed };
        }
      }
    } catch (e) {
      logger.warn('Failed to load saved passwords from local storage:', e);
    }
  },

  persistBlobs() {
    getCoreStorage().setItem(LS_KEY, JSON.stringify(this._encryptedStored));
  },

  /**
   * Decrypts saved entries into memory and rewrites old-format entries as v2. Entries that
   * cannot be read (no key record, wrong key, corrupt) are dropped. Without IndexedDB or
   * WebCrypto old entries are used for this session and deleted, not re-saved.
   */
  hydrate(): Promise<void> {
    return this._enqueue(async () => {
      const entries = Object.entries(this._encryptedStored);
      if (entries.length === 0) return;
      let changed = false;
      const readKey = await loadWrapKey(false);
      const legacy: [string, string][] = [];
      for (const [key, blob] of entries) {
        if (typeof blob !== 'string') {
          delete this._encryptedStored[key];
          changed = true;
        } else if (blob.startsWith(V2_PREFIX)) {
          try {
            if (!readKey) throw new Error('no wrapping key');
            const plain = await unwrap(readKey, key, blob);
            this.inMemoryPasswords[key] ??= plain;
          } catch {
            delete this._encryptedStored[key];
            changed = true;
          }
        } else {
          legacy.push([key, blob]);
        }
      }
      if (legacy.length > 0) {
        const writeKey = readKey ?? (await loadWrapKey(true));
        for (const [key, blob] of legacy) {
          const plain = decodeLegacy(key, blob);
          delete this._encryptedStored[key];
          changed = true;
          if (!plain) continue;
          this.inMemoryPasswords[key] ??= plain;
          if (writeKey) this._encryptedStored[key] = await wrap(writeKey, key, plain);
        }
      }
      if (changed) {
        try {
          this.persistBlobs();
        } catch (e) {
          logger.warn('Failed to rewrite saved passwords:', e);
        }
      }
    });
  },

  getPassword(path: string): string | undefined {
    const key = buildKey(path);
    const found = this.inMemoryPasswords[key];
    if (found !== undefined) {
      if (!unlockedFiles.value[path])
        unlockedFiles.value = { ...unlockedFiles.value, [path]: true };
      return found;
    }
    return undefined;
  },

  setPassword(path: string, password: string, remember: boolean) {
    const key = buildKey(path);
    this.inMemoryPasswords[key] = password;
    unlockedFiles.value = { ...unlockedFiles.value, [path]: true };

    if (remember) {
      // Persisting is async (WebCrypto); without a key nothing is written.
      void this._enqueue(async () => {
        try {
          const wrapKey = await loadWrapKey(true);
          if (!wrapKey) return;
          this._encryptedStored[key] = await wrap(wrapKey, key, password);
          this.persistBlobs();
        } catch (e) {
          logger.warn('Failed to remember password:', e);
        }
      });
    }
  },

  clearPassword(path: string) {
    const key = buildKey(path);
    delete this.inMemoryPasswords[key];
    delete this._encryptedStored[key];

    const newUnlocked = { ...unlockedFiles.value };
    delete newUnlocked[path];
    unlockedFiles.value = newUnlocked;

    void this._enqueue(async () => {
      try {
        const raw = getCoreStorage().getItem(LS_KEY);
        const stored = raw ? JSON.parse(raw) : {};
        if (stored[key]) {
          delete stored[key];
          getCoreStorage().setItem(LS_KEY, JSON.stringify(stored));
        }
      } catch {
        // ignore
      }
    });
  },
};

// Initialize from storage on module load
store.loadFromStorage();
void store.hydrate();

export const passwordStore = store;
