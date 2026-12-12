import { describe, expect, it } from 'vitest';
import { loginRedirectTarget } from './login-redirect';

describe('loginRedirectTarget', () => {
  it('keeps query and fragment of a deep link', () => {
    expect(
      loginRedirectTarget({ pathname: '/quick-todo', search: '?repo=a/b', hash: '#text=Hi&url=x' }),
    ).toBe('/quick-todo?repo=a/b#text=Hi&url=x');
  });
  it('skips the start page', () => {
    expect(loginRedirectTarget({ pathname: '/', search: '', hash: '#x' })).toBeNull();
  });
});
