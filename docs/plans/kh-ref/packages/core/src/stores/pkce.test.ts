import { describe, expect, it } from 'vitest';
import { challengeOf, createVerifier } from './pkce.js';

describe('PKCE', () => {
  it('creates a 43-character base64url verifier from 32 random bytes', () => {
    const verifier = createVerifier();
    expect(verifier).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(createVerifier()).not.toBe(verifier);
  });

  it('derives the S256 challenge: base64url of the SHA-256 digest, unpadded', async () => {
    // SHA-256("abc") is the FIPS 180-2 vector ba7816bf…f20015ad.
    expect(await challengeOf('abc')).toBe('ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0');
  });
});
