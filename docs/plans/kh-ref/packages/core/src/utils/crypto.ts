/**
 * Web Crypto API utilities for AES-GCM encryption/decryption
 */

const LEGACY_ITERATIONS = 100_000;

// Bounds on the iteration count a kh2 header may ask for: below this the file is weaker than the
// legacy format; above it a hostile file could pin the CPU (worst on mobile, where PBKDF2 is pure JS).
const KH2_MIN_ITERATIONS = 100_000;
const KH2_MAX_ITERATIONS = 5_000_000;
const KH2_KDF = 'pbkdf2-sha256';
const HEX = /^(?:[0-9a-f]{2})+$/i;

interface Envelope {
  iterations: number;
  salt: Uint8Array;
  iv: Uint8Array;
  cipherText: Uint8Array;
}

// Helper to derive a key from a password
async function deriveKey(
  password: string,
  salt: Uint8Array,
  iterations = LEGACY_ITERATIONS,
): Promise<CryptoKey> {
  const enc = new TextEncoder();

  // Import the password as key material
  const keyMaterial = await window.crypto.subtle.importKey(
    'raw',
    enc.encode(password),
    { name: 'PBKDF2' },
    false,
    ['deriveBits', 'deriveKey'],
  );

  // Derive the AES-GCM key using PBKDF2
  return window.crypto.subtle.deriveKey(
    {
      name: 'PBKDF2',
      salt: salt.buffer as ArrayBuffer,
      iterations,
      hash: 'SHA-256',
    },
    keyMaterial,
    { name: 'AES-GCM', length: 256 },
    true,
    ['encrypt', 'decrypt'],
  );
}

// Convert ArrayBuffer to Hex String
function bufferToHex(buffer: ArrayBuffer): string {
  const byteArr = new Uint8Array(buffer);
  let hexString = '';
  for (const byte of byteArr) {
    hexString += byte.toString(16).padStart(2, '0');
  }
  return hexString;
}

// Convert Hex String to Uint8Array
function hexToBuffer(hexString: string): Uint8Array {
  if (hexString.length % 2 !== 0) throw new Error('Invalid hex string');
  const buffer = new Uint8Array(hexString.length / 2);
  for (let i = 0; i < hexString.length; i += 2) {
    buffer[i / 2] = parseInt(hexString.substring(i, i + 2), 16);
  }
  return buffer;
}

/**
 * Encrypts a plain text string using a password.
 * Returns a hex string representation of the form:
 * `salt:iv:ciphertext`
 */
export async function encrypt(text: string, password: string): Promise<string> {
  const enc = new TextEncoder();

  // Generate random salt and IV
  const salt = window.crypto.getRandomValues(new Uint8Array(16));
  const iv = window.crypto.getRandomValues(new Uint8Array(12));

  const key = await deriveKey(password, salt);

  const cipherBuffer = await window.crypto.subtle.encrypt(
    {
      name: 'AES-GCM',
      iv: iv.buffer as ArrayBuffer,
    },
    key,
    enc.encode(text),
  );

  const saltHex = bufferToHex(salt.buffer);
  const ivHex = bufferToHex(iv.buffer);
  const cipherHex = bufferToHex(cipherBuffer);

  const rawHex = `${saltHex}:${ivHex}:${cipherHex}`;

  // Base64 encode the string to prevent transmission truncation or formatting issues
  // in GitHub text files / JSON stringification.
  return btoa(rawHex);
}

/**
 * Decrypts a cipher text string using a password. Accepts the original `salt:iv:ciphertext`
 * and `kh2:<kdf>:<iterations>:salt:iv:ciphertext`, each raw or base64-wrapped.
 * The passphrase is NFC-normalised; on failure the raw form is tried once.
 * Returns the decrypted plain text string.
 */
export async function decrypt(encryptedHex: string, password: string): Promise<string> {
  const envelope = parseEnvelope(encryptedHex);
  const normalized = password.normalize('NFC');
  try {
    return await decryptWith(envelope, normalized);
  } catch (err) {
    // Files written before normalisation used whatever form the keyboard produced.
    if (normalized === password) throw err;
    return decryptWith(envelope, password);
  }
}

function parseEnvelope(input: string): Envelope {
  let cleanedStr = input.trim();

  // If there are no colons, assume it is base64 encoded (the new standard).
  // If there are colons, it is the old fallback raw hex format.
  if (!cleanedStr.includes(':')) {
    try {
      cleanedStr = atob(cleanedStr);
    } catch (_e) {
      throw new Error('Invalid encrypted format. Expected base64 or salt:iv:ciphertext.');
    }
  }

  const parts = cleanedStr.split(':');
  if (parts[0] === 'kh2') return parseKh2(parts);
  if (parts.length !== 3) {
    throw new Error(
      'Invalid encrypted format. The file is corrupted, empty, or not encrypted. Expected salt:iv:ciphertext.',
    );
  }

  return {
    iterations: LEGACY_ITERATIONS,
    salt: hexToBuffer(parts[0] as string),
    iv: hexToBuffer(parts[1] as string),
    cipherText: hexToBuffer(parts[2] as string),
  };
}

function parseKh2(parts: string[]): Envelope {
  if (parts.length !== 6) {
    throw new Error('Invalid encrypted format. Expected kh2:kdf:iterations:salt:iv:ciphertext.');
  }
  const [, kdf, iterStr, saltHex, ivHex, cipherHex] = parts as [
    string,
    string,
    string,
    string,
    string,
    string,
  ];
  if (kdf !== KH2_KDF) throw new Error(`Unsupported encryption KDF: ${kdf.slice(0, 32)}`);
  const iterations = /^[1-9][0-9]{0,8}$/.test(iterStr) ? Number(iterStr) : Number.NaN;
  if (!(iterations >= KH2_MIN_ITERATIONS && iterations <= KH2_MAX_ITERATIONS)) {
    throw new Error('Invalid encrypted format. Iteration count out of range.');
  }
  // 16-byte salt minimum, 96-bit GCM nonce, and at least the 16-byte GCM tag.
  if (!HEX.test(saltHex) || saltHex.length < 32) throw new Error('Invalid encrypted salt.');
  if (!HEX.test(ivHex) || ivHex.length !== 24) throw new Error('Invalid encrypted IV.');
  if (!HEX.test(cipherHex) || cipherHex.length < 32) throw new Error('Invalid ciphertext.');
  return {
    iterations,
    salt: hexToBuffer(saltHex),
    iv: hexToBuffer(ivHex),
    cipherText: hexToBuffer(cipherHex),
  };
}

async function decryptWith(envelope: Envelope, password: string): Promise<string> {
  const key = await deriveKey(password, envelope.salt, envelope.iterations);

  const decryptedBuffer = await window.crypto.subtle.decrypt(
    {
      name: 'AES-GCM',
      iv: envelope.iv.buffer as ArrayBuffer,
    },
    key,
    envelope.cipherText.buffer as ArrayBuffer,
  );

  const dec = new TextDecoder();
  return dec.decode(decryptedBuffer);
}
