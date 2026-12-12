import type { CellValue, ColumnFormat, ColumnMeta } from './types.js';
import { dateToSerial, formatNumber, toText } from './values.js';

interface Separators {
  readonly group: string;
  readonly decimal: string;
  /** Order of date fields, e.g. ['d','m','y'] for de-DE. */
  readonly dateOrder: readonly ('d' | 'm' | 'y')[];
}

const safeLocale = (locale: string): string => {
  try {
    return Intl.getCanonicalLocales(locale)[0] ?? 'en-US';
  } catch {
    return 'en-US';
  }
};

const separatorCache = new Map<string, Separators>();

const separators = (locale: string): Separators => {
  const key = safeLocale(locale);
  let s = separatorCache.get(key);
  if (!s) {
    const parts = new Intl.NumberFormat(key).formatToParts(12345.6);
    const group = parts.find((p) => p.type === 'group')?.value ?? ',';
    const decimal = parts.find((p) => p.type === 'decimal')?.value ?? '.';
    const dateOrder = new Intl.DateTimeFormat(key, { timeZone: 'UTC' })
      .formatToParts(new Date(Date.UTC(2026, 10, 25)))
      .flatMap((p) =>
        p.type === 'day'
          ? ['d' as const]
          : p.type === 'month'
            ? ['m' as const]
            : p.type === 'year'
              ? ['y' as const]
              : [],
      );
    s = {
      group,
      decimal,
      dateOrder: dateOrder.length === 3 ? dateOrder : ['m', 'd', 'y'],
    };
    separatorCache.set(key, s);
  }
  return s;
};

const NUMERIC = /^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i;
const isSpace = (c: string): boolean => /^[\s  ']$/.test(c);
const escapeRe = (c: string): string => c.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** Locale number text → canonical number text, or null when it is not a number in that locale. */
const parseLocalNumber = (text: string, { group, decimal }: Separators): string | null => {
  const t = text.trim().replace(/[\s  ]/g, isSpace(group) ? group : '');
  const g = escapeRe(group);
  const d = escapeRe(decimal);
  const grouped = new RegExp(`^([+-]?\\d{1,3}(?:${g}\\d{3})+)(?:${d}(\\d+))?$`);
  const plain = new RegExp(`^([+-]?\\d*)(?:${d}(\\d+))?$`);
  const m = grouped.exec(t) ?? plain.exec(t);
  if (m && /\d/.test(`${m[1] ?? ''}${m[2] ?? ''}`)) {
    const int = (m[1] as string).split(group).join('');
    return m[2] !== undefined
      ? `${int === '' || int === '+' || int === '-' ? `${int}0` : int}.${m[2]}`
      : int;
  }
  return NUMERIC.test(t) ? t : null;
};

const mapOutsideStrings = (s: string, f: (ch: string) => string): string => {
  let out = '';
  let inStr = false;
  for (const ch of s) {
    if (ch === '"') inStr = !inStr;
    out += inStr || ch === '"' ? ch : f(ch);
  }
  return out;
};

const parseLocalDate = (text: string, order: readonly string[]): string | null => {
  const iso = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(text);
  let y: number;
  let m: number;
  let d: number;
  if (iso) {
    [y, m, d] = [Number(iso[1]), Number(iso[2]), Number(iso[3])] as [number, number, number];
  } else {
    const p = /^(\d{1,4})[./-](\d{1,2})[./-](\d{1,4})$/.exec(text);
    if (!p) return null;
    const f: Record<string, number> = {};
    order.forEach((k, i) => {
      f[k] = Number(p[i + 1]);
    });
    if ((p[order.indexOf('y') + 1] as string).length < 2) return null;
    y = f.y as number;
    m = f.m as number;
    d = f.d as number;
    if (y < 100) y += 2000;
  }
  if (dateToSerial(y, m, d) === null) return null;
  return `${String(y).padStart(4, '0')}-${String(m).padStart(2, '0')}-${String(d).padStart(2, '0')}`;
};

/** User or pasted text in `locale` → canonical file input (+ column format it implies). */
export const fromLocalInput = (
  text: string,
  locale: string,
): { input: string; format?: ColumnFormat } => {
  const sep = separators(locale);
  if (text.startsWith('=')) {
    if (sep.decimal !== ',') return { input: text };
    return {
      input: mapOutsideStrings(text, (c) => (c === ',' ? '.' : c === ';' ? ',' : c)),
    };
  }
  const trimmed = text.trim();
  if (trimmed === '') return { input: text === '' ? '' : text };
  if (trimmed.endsWith('%')) {
    const n = parseLocalNumber(trimmed.slice(0, -1), sep);
    if (n !== null) return { input: formatNumber(Number(n) / 100), format: 'percent' };
  }
  const date = parseLocalDate(trimmed, sep.dateOrder);
  if (date !== null) return { input: date, format: 'date' };
  const n = parseLocalNumber(trimmed, sep);
  if (n !== null) return { input: formatNumber(Number(n)) === n ? n : n.replace(/^\+/, '') };
  return { input: text };
};

/** Canonical file input → text for the edit box in `locale`. */
export const toLocalInput = (input: string, locale: string): string => {
  const { decimal } = separators(locale);
  if (decimal === '.') return input;
  if (input.startsWith('=')) {
    return mapOutsideStrings(input, (c) => (c === ',' ? ';' : c === '.' ? ',' : c));
  }
  return NUMERIC.test(input) ? input.replace('.', decimal) : input;
};

const nfCache = new Map<string, Intl.NumberFormat | Intl.DateTimeFormat>();

const formatter = (
  locale: string,
  kind: string,
  make: (l: string) => Intl.NumberFormat | Intl.DateTimeFormat,
) => {
  const key = `${locale}|${kind}`;
  let f = nfCache.get(key);
  if (!f) {
    f = make(safeLocale(locale));
    nfCache.set(key, f);
  }
  return f;
};

const nf = (locale: string, kind: string, o: Intl.NumberFormatOptions): Intl.NumberFormat =>
  formatter(locale, kind, (l) => new Intl.NumberFormat(l, o)) as Intl.NumberFormat;

export const formatValue = (v: CellValue, meta: ColumnMeta | undefined, locale: string): string => {
  if (v.kind !== 'number') return toText(v);
  const n = v.value;
  switch (meta?.format) {
    case 'text':
      return formatNumber(n);
    case 'integer':
      return nf(locale, 'int', { maximumFractionDigits: 0 }).format(n);
    case 'number':
      return nf(locale, 'num', { minimumFractionDigits: 2, maximumFractionDigits: 2 }).format(n);
    case 'percent':
      return nf(locale, 'pct', { style: 'percent', maximumFractionDigits: 2 }).format(n);
    case 'currency': {
      const cur = meta.currency ?? 'EUR';
      try {
        return nf(locale, `cur:${cur}`, { style: 'currency', currency: cur }).format(n);
      } catch {
        return nf(locale, 'num', { minimumFractionDigits: 2, maximumFractionDigits: 2 }).format(n);
      }
    }
    case 'date': {
      const f = formatter(
        locale,
        'date',
        (l) =>
          new Intl.DateTimeFormat(l, {
            year: 'numeric',
            month: '2-digit',
            day: '2-digit',
            timeZone: 'UTC',
          }),
      ) as Intl.DateTimeFormat;
      return f.format(new Date((Math.floor(n) - 25_569) * 86_400_000));
    }
    default:
      return Number.isInteger(n) && Math.abs(n) < 1e21
        ? nf(locale, 'plain-int', { useGrouping: false, maximumFractionDigits: 0 }).format(n)
        : nf(locale, 'plain', { useGrouping: false, maximumSignificantDigits: 10 }).format(n);
  }
};
