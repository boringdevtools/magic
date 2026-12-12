import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

const headers = readFileSync(resolve(process.cwd(), 'public/_headers'), 'utf8');
const html = readFileSync(resolve(process.cwd(), 'index.html'), 'utf8');

const headerValue = (name: string): string => {
  const line = headers
    .split('\n')
    .find((l) => l.trim().toLowerCase().startsWith(`${name.toLowerCase()}:`));
  return line ? line.slice(line.indexOf(':') + 1).trim() : '';
};
const directive = (policy: string, name: string): string =>
  policy
    .split(';')
    .map((d) => d.trim())
    .find((d) => d.startsWith(`${name} `)) ?? '';

describe('console security headers', () => {
  it('applies to every path', () => {
    expect(headers).toMatch(/^\/\*\s*$/m);
  });

  it('enforces the baseline CSP', () => {
    const csp = headerValue('Content-Security-Policy');
    expect(csp).toContain("frame-ancestors 'none'");
    expect(csp).toContain("object-src 'none'");
    expect(csp).toContain("base-uri 'none'");
  });

  it('reports the strict script policy without unsafe-inline or https:', () => {
    const script = directive(headerValue('Content-Security-Policy-Report-Only'), 'script-src');
    expect(script).not.toBe('');
    expect(script).not.toContain("'unsafe-inline'");
    expect(script).not.toContain('https:');
  });

  it('sets the other hardening headers', () => {
    expect(headerValue('X-Frame-Options')).toBe('DENY');
    expect(headerValue('X-Content-Type-Options')).toBe('nosniff');
    expect(headerValue('Referrer-Policy')).toBe('no-referrer');
    expect(headerValue('Cross-Origin-Opener-Policy')).toBe('same-origin');
    expect(headerValue('Permissions-Policy')).toContain('camera=()');
  });

  it('keeps no inline script body in index.html', () => {
    const bodies = [...html.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/g)].map((m) =>
      m[1]?.trim(),
    );
    expect(bodies.every((b) => b === '')).toBe(true);
  });
});
