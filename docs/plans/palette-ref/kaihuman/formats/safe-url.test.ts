import { describe, expect, it } from 'vitest';
import { safeHref, toSafeUrl } from './safe-url.js';

describe('toSafeUrl', () => {
  it('accepts http and https', () => {
    expect(toSafeUrl('https://a.example/x')).toBe('https://a.example/x');
    expect(toSafeUrl('http://a.example/x?q=1#h')).toBe('http://a.example/x?q=1#h');
    expect(toSafeUrl('  https://a.example/x  ')).toBe('https://a.example/x');
  });

  it.each([
    'javascript:alert(1)',
    'JaVaScRiPt:alert(1)',
    '  javascript:alert(1)',
    'java\tscript:alert(1)',
    '\tjavascript:alert(1)',
    'data:text/html,<script>alert(1)</script>',
    'vbscript:msgbox(1)',
    'file:///etc/passwd',
    '//evil.example/x',
    '/relative',
    '',
  ])('rejects %j', (value) => {
    expect(toSafeUrl(value)).toBeNull();
  });
});

describe('safeHref', () => {
  it('returns undefined for anything but http(s)', () => {
    expect(safeHref('https://a.example')).toBe('https://a.example');
    expect(safeHref('javascript:alert(1)')).toBeUndefined();
    expect(safeHref(undefined)).toBeUndefined();
  });
});
