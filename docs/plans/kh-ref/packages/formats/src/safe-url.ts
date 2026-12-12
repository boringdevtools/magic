/** A URL known to use `http:` or `https:`; the only kind that may reach an `href`. */
export type SafeUrl = string & { readonly __brand: 'SafeUrl' };

/**
 * Parses with `new URL()` so case, leading whitespace and tab-split schemes are normalised the
 * way a browser does before the scheme is checked. Returns the original text, trimmed.
 */
export const toSafeUrl = (value: unknown): SafeUrl | null => {
  // Stored files are hand-editable, so a non-string is as untrusted as a bad scheme.
  const trimmed = typeof value === 'string' ? value.trim() : '';
  if (!trimmed) return null;
  try {
    const { protocol } = new URL(trimmed);
    return protocol === 'http:' || protocol === 'https:' ? (trimmed as SafeUrl) : null;
  } catch {
    return null;
  }
};

/** `toSafeUrl` for optional user-typed fields, where "no link" is `undefined`. */
export const safeHref = (url?: string): SafeUrl | undefined => toSafeUrl(url) ?? undefined;
