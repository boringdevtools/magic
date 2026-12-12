import { afterEach, describe, expect, it, vi } from 'vitest';
import { decrypt } from './crypto.js';

// Checked-in ciphertexts. If one of these stops decrypting, users are locked out of real files.
// Today's format: base64("<salt hex>:<iv hex>:<ciphertext hex>"), PBKDF2-SHA256 100k, passphrase "hunter2".
const V1_FIXTURE =
  'ZDFmMGRiZjlhOTRhYzJhZDVjODU0YTY4Y2E4MmI2M2M6YTg2MWMwZDA1ZTA0YTNhYTkyMDgzMmYxOjdlYTM5YzcxOGFjNjY3ODc1YjVjMWVmZTBmYWEzMzUzY2Q1NGFkYTczMDVmM2RkOGQ1MTllMDM3ZjFkYWY3YTE5YTQ2NDE2NTRiYmI=';
const V1_PLAIN = 'v1 plain — ünïcode';

const NFC_PASS = 'café rösti';
const NFD_PASS = NFC_PASS.normalize('NFD');

// Today's format, written with the decomposed (NFD) passphrase, as a decomposed keyboard would have.
const V1_NFD_FIXTURE =
  'MzdhYzE1YmJiZjVjZDMxZGJiOGMzMzRiZWY3OWU5YTQ6YWNlZTlhMjI2OTExYWNiOGM2MTA5MTM5OjBkMTdhZjBjMGZiM2VmMGQ2YjlmNDM5MWM1N2ZlMzQ4MDA2Yjk4NTkyYjA3ZDQ5YTg1OGMxNjU5Nzg2MjgyMDU1MzZjZGNiZmYyNjZkNjRhNTlmYjkwOWQ2YzBlYzQ3Yjg5Y2Q=';

// base64("kh2:pbkdf2-sha256:100000:<salt>:<iv>:<ciphertext>"), written with the NFC passphrase.
const KH2_FIXTURE =
  'a2gyOnBia2RmMi1zaGEyNTY6MTAwMDAwOmM4NDViNjFjNTEwMjYzMTJjMzcwMTMyNTM3M2I4NzQ5OjA1MDNmNTYyNjBjZDkwY2E5ZWFjMTU3YTpmMTQzOGMzMjM5NDQ4NDIzMWExNjYzODUyZmU5ODRiNWU2Nzk1M2NiZWI0MTgxNDMwYjgzMmI0OWFmNWRhYmEyMGM3Mjg1ZjdmMmFhMzA=';
const KH2_PLAIN = 'kh2 plain — ünïcode';

const kh2With = (iterations: string, kdf = 'pbkdf2-sha256'): string => {
  const [, , , ...rest] = atob(KH2_FIXTURE).split(':');
  return btoa(['kh2', kdf, iterations, ...rest].join(':'));
};

describe('decrypt', () => {
  afterEach(() => vi.restoreAllMocks());

  it('opens a checked-in file in the original format', async () => {
    expect(await decrypt(V1_FIXTURE, 'hunter2')).toBe(V1_PLAIN);
  });

  it('opens the original format without the base64 wrapper', async () => {
    expect(await decrypt(atob(V1_FIXTURE), 'hunter2')).toBe(V1_PLAIN);
  });

  it('opens a checked-in kh2 file', async () => {
    expect(await decrypt(KH2_FIXTURE, NFC_PASS)).toBe(KH2_PLAIN);
  });

  it('opens a kh2 file from either the NFC or the NFD form of the passphrase', async () => {
    expect(await decrypt(KH2_FIXTURE, NFD_PASS)).toBe(KH2_PLAIN);
    expect(await decrypt(KH2_FIXTURE, NFC_PASS)).toBe(KH2_PLAIN);
  });

  it('still opens an old file written from a decomposed keyboard', async () => {
    expect(await decrypt(V1_NFD_FIXTURE, NFD_PASS)).toBe('written from a decomposed keyboard');
  });

  it('rejects a wrong passphrase on both formats', async () => {
    await expect(decrypt(V1_FIXTURE, 'nope')).rejects.toThrow();
    await expect(decrypt(KH2_FIXTURE, 'nope')).rejects.toThrow();
  });

  it.each([
    '10',
    '99999',
    '5000001',
    '1000000000',
    '-600000',
    '6e5',
    '0x927c0',
    '',
  ])('rejects %s iterations without running the KDF', async (iterations) => {
    const importKey = vi.spyOn(window.crypto.subtle, 'importKey');
    const deriveKey = vi.spyOn(window.crypto.subtle, 'deriveKey');
    await expect(decrypt(kh2With(iterations), NFC_PASS)).rejects.toThrow(/iteration/i);
    expect(importKey).not.toHaveBeenCalled();
    expect(deriveKey).not.toHaveBeenCalled();
  });

  it('rejects an unknown KDF without running it', async () => {
    const deriveKey = vi.spyOn(window.crypto.subtle, 'deriveKey');
    await expect(decrypt(kh2With('100000', 'argon2id'), NFC_PASS)).rejects.toThrow(/kdf/i);
    expect(deriveKey).not.toHaveBeenCalled();
  });

  it('rejects a kh2 header with a malformed salt, iv or ciphertext', async () => {
    const [, kdf, iter, salt, iv, ct] = atob(KH2_FIXTURE).split(':');
    const bad = (s: string, i: string, c: string) => btoa(['kh2', kdf, iter, s, i, c].join(':'));
    await expect(decrypt(bad('zz', iv as string, ct as string), NFC_PASS)).rejects.toThrow();
    await expect(decrypt(bad(salt as string, '00', ct as string), NFC_PASS)).rejects.toThrow();
    await expect(decrypt(bad(salt as string, iv as string, ''), NFC_PASS)).rejects.toThrow();
    await expect(decrypt(`${atob(KH2_FIXTURE)}:extra`, NFC_PASS)).rejects.toThrow();
  });
});
