import { passwordStore } from '@kaihuman/core';
import { beforeEach, describe, expect, it } from 'vitest';

describe('passwordStore.loadFromStorage', () => {
  beforeEach(() => {
    localStorage.clear();
    passwordStore._encryptedStored = {};
  });

  it('moves passwords saved under the key used before the rename', () => {
    localStorage.setItem('lifosy_saved_passwords', JSON.stringify({ 'o/r:a.enc': 'blob' }));

    passwordStore.loadFromStorage();

    expect(localStorage.getItem('lifosy_saved_passwords')).toBeNull();
    expect(JSON.parse(localStorage.getItem('kaihuman_saved_passwords') ?? '')).toEqual({
      'o/r:a.enc': 'blob',
    });
    expect(passwordStore._encryptedStored).toEqual({ 'o/r:a.enc': 'blob' });
  });

  it('keeps passwords already under the new key over old ones', () => {
    localStorage.setItem('lifosy_saved_passwords', JSON.stringify({ 'o/r:a.enc': 'old' }));
    localStorage.setItem('kaihuman_saved_passwords', JSON.stringify({ 'o/r:a.enc': 'new' }));

    passwordStore.loadFromStorage();

    expect(localStorage.getItem('lifosy_saved_passwords')).toBeNull();
    expect(passwordStore._encryptedStored).toEqual({ 'o/r:a.enc': 'new' });
  });
});

// The pre-v2 routine, reproduced so fixtures can be built and the new blobs checked against it.
function legacyKeystream(seed: string, length: number): Uint8Array {
  const seedBytes = new TextEncoder().encode(seed);
  const stream = new Uint8Array(length);
  let h = 5381;
  for (let i = 0; i < length; i++) {
    h = (Math.imul(h, 33) ^ (seedBytes[i % seedBytes.length] ?? 0)) | 0;
    stream[i] = (h >>> 0) & 0xff;
  }
  return stream;
}
function legacyXor(data: Uint8Array, repo: string): Uint8Array {
  const stream = legacyKeystream(`lfs-pwstore-2025-k7v9x:${repo}`, data.length);
  return data.map((b, i) => b ^ (stream[i] ?? 0));
}
const legacyObfuscate = (plain: string, repo: string) =>
  btoa(String.fromCharCode(...legacyXor(new TextEncoder().encode(plain), repo)));
function legacyDeobfuscate(encoded: string, repo: string): string {
  const data = Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0));
  return new TextDecoder().decode(legacyXor(data, repo));
}

const PASSPHRASE = 'test-passphrase-not-real';
const LS = 'kaihuman_saved_passwords';

function clearWrapKey() {
  return new Promise<void>((resolve, reject) => {
    const open = indexedDB.open('life-os-db');
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const db = open.result;
      if (!db.objectStoreNames.contains('auth')) return resolve(db.close());
      const tx = db.transaction('auth', 'readwrite');
      tx.objectStore('auth').delete('pw-wrap-key');
      tx.oncomplete = () => {
        db.close();
        resolve();
      };
      tx.onerror = () => reject(tx.error);
    };
  });
}

describe('passwordStore saved passphrases (v2)', () => {
  beforeEach(async () => {
    await passwordStore.settled();
    localStorage.clear();
    passwordStore._encryptedStored = {};
    passwordStore.inMemoryPasswords = {};
    await clearWrapKey();
  });

  it('stores a v2 blob that is not the old format and hides the passphrase', async () => {
    passwordStore.setPassword('a.enc', PASSPHRASE, true);
    await passwordStore.settled();

    const stored = JSON.parse(localStorage.getItem(LS) ?? '{}') as Record<string, string>;
    const blob = stored['a.enc'] ?? '';
    expect(blob.startsWith('v2:')).toBe(true);
    expect(blob).not.toContain(PASSPHRASE);
    let old: string | undefined;
    try {
      old = legacyDeobfuscate(blob, 'unknown');
    } catch {
      old = undefined;
    }
    expect(old).not.toBe(PASSPHRASE);
  });

  it('reloads a v2 blob into memory', async () => {
    passwordStore.setPassword('a.enc', PASSPHRASE, true);
    await passwordStore.settled();
    passwordStore.inMemoryPasswords = {};
    passwordStore._encryptedStored = {};

    passwordStore.loadFromStorage();
    await passwordStore.hydrate();

    expect(passwordStore.getPassword('a.enc')).toBe(PASSPHRASE);
  });

  it('rewrites an old-format entry as v2 and removes the old blob', async () => {
    const oldBlob = legacyObfuscate(PASSPHRASE, 'unknown');
    localStorage.setItem(LS, JSON.stringify({ 'a.enc': oldBlob }));

    passwordStore.loadFromStorage();
    await passwordStore.hydrate();

    expect(passwordStore.getPassword('a.enc')).toBe(PASSPHRASE);
    const raw = localStorage.getItem(LS) ?? '';
    expect(raw).not.toContain(oldBlob);
    const stored = JSON.parse(raw) as Record<string, string>;
    expect(stored['a.enc']?.startsWith('v2:')).toBe(true);
  });

  it('drops v2 blobs without throwing when the key record is gone', async () => {
    passwordStore.setPassword('a.enc', PASSPHRASE, true);
    await passwordStore.settled();
    passwordStore.inMemoryPasswords = {};
    passwordStore._encryptedStored = {};
    await clearWrapKey();

    passwordStore.loadFromStorage();
    await expect(passwordStore.hydrate()).resolves.toBeUndefined();

    expect(passwordStore.getPassword('a.enc')).toBeUndefined();
    expect(JSON.parse(localStorage.getItem(LS) ?? '{}')).toEqual({});
  });
});
