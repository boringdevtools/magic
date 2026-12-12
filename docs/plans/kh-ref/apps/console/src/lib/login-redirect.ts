/**
 * Where to return after sign-in. Keeps the query (`?repo=`) and the fragment: the mail
 * deep link `/quick-todo#text=…` carries its data in the fragment, which login would drop.
 * `null` for the start page, which needs no redirect.
 */
export const loginRedirectTarget = (loc: { pathname: string; search: string; hash: string }) =>
  loc.pathname === '/' ? null : `${loc.pathname}${loc.search}${loc.hash}`;
