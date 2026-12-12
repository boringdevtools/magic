import type { CellValue, SheetErrorCode } from './types.js';
import { bool, compareValues, EMPTY, err, num, str, toBool, toNumber, toText } from './values.js';

export type FnArg =
  | { readonly kind: 'value'; readonly value: CellValue }
  | { readonly kind: 'range'; readonly values: CellValue[][] };

export interface EvalCtx {
  today(): number;
}

export type SheetFn = (args: FnArg[], ctx: EvalCtx) => CellValue;

const scalar = (a: FnArg | undefined): CellValue => {
  if (!a) return EMPTY;
  return a.kind === 'value' ? a.value : (a.values[0]?.[0] ?? EMPTY);
};

const firstError = (args: readonly FnArg[]): CellValue | null => {
  for (const a of args) {
    if (a.kind === 'value') {
      if (a.value.kind === 'error') return a.value;
    } else for (const row of a.values) for (const v of row) if (v.kind === 'error') return v;
  }
  return null;
};

/** Numbers for aggregation: range cells keep only numbers; direct values coerce. */
const collectNumbers = (args: readonly FnArg[]): number[] | CellValue => {
  const out: number[] = [];
  for (const a of args) {
    if (a.kind === 'range') {
      for (const row of a.values)
        for (const v of row) {
          if (v.kind === 'error') return v;
          if (v.kind === 'number') out.push(v.value);
        }
    } else {
      if (a.value.kind === 'error') return a.value;
      if (a.value.kind === 'empty') continue;
      const n = toNumber(a.value);
      if (typeof n === 'string') return err(n);
      out.push(n);
    }
  }
  return out;
};

const isCellValue = (x: unknown[] | CellValue): x is CellValue => !Array.isArray(x);

const aggregate =
  (fn: (nums: number[]) => CellValue): SheetFn =>
  (args) => {
    const nums = collectNumbers(args);
    return isCellValue(nums) ? nums : fn(nums);
  };

const sum = (n: number[]) => n.reduce((a, b) => a + b, 0);

const roundTo = (x: number, digits: number): number => {
  const d = Math.trunc(digits);
  const abs = Math.abs(x);
  const s = String(abs);
  if (s.includes('e')) return x;
  const shifted = Math.round(Number(`${s}e${d}`));
  const r = Number(`${shifted}e${-d}`);
  return x < 0 ? -r : r;
};

const wildcardRe = (pattern: string): RegExp => {
  let re = '';
  for (let i = 0; i < pattern.length; i++) {
    const c = pattern[i] as string;
    if (c === '~' && i + 1 < pattern.length) {
      re += (pattern[++i] as string).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    } else if (c === '*') re += '.*';
    else if (c === '?') re += '.';
    else re += c.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  }
  return new RegExp(`^${re}$`, 'is');
};

const NUMERIC = /^\s*[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?\s*$/i;

export const matchesCriterion = (v: CellValue, criterion: CellValue): boolean => {
  if (criterion.kind === 'number') return v.kind === 'number' && v.value === criterion.value;
  if (criterion.kind === 'boolean') return v.kind === 'boolean' && v.value === criterion.value;
  if (criterion.kind === 'empty') return v.kind === 'empty';
  if (criterion.kind === 'error') return v.kind === 'error' && v.value === criterion.value;
  const text = criterion.value;
  const m = /^(>=|<=|<>|>|<|=)?([\s\S]*)$/.exec(text) as RegExpExecArray;
  const op = m[1] ?? '=';
  const operand = m[2] as string;
  const eq = (): boolean => {
    if (operand === '') return v.kind === 'empty' || (v.kind === 'string' && v.value === '');
    if (NUMERIC.test(operand)) {
      const n = Number(operand);
      if (v.kind === 'number') return v.value === n;
    }
    const up = operand.toUpperCase();
    if (up === 'TRUE' || up === 'FALSE') {
      if (v.kind === 'boolean') return v.value === (up === 'TRUE');
    }
    if (v.kind === 'string') return wildcardRe(operand).test(v.value);
    return false;
  };
  if (op === '=') return eq();
  if (op === '<>') return !eq();
  let cmp: number;
  if (NUMERIC.test(operand)) {
    if (v.kind !== 'number') return false;
    cmp = v.value - Number(operand);
  } else {
    if (v.kind !== 'string') return false;
    cmp = compareValues(v, str(operand));
  }
  return op === '>' ? cmp > 0 : op === '>=' ? cmp >= 0 : op === '<' ? cmp < 0 : cmp <= 0;
};

const rangeValues = (a: FnArg | undefined): CellValue[][] | null =>
  a?.kind === 'range' ? a.values : a ? [[a.value]] : null;

/** Cells of `range` matching `criterion`, paired with the same offset in `sumRange`. */
const matchedPairs = (args: FnArg[]): Array<[CellValue, CellValue]> | CellValue => {
  const range = rangeValues(args[0]);
  if (!range || args.length < 2) return err('#VALUE!');
  const criterion = scalar(args[1]);
  if (criterion.kind === 'error') return criterion;
  const sumRange = rangeValues(args[2]) ?? range;
  const out: Array<[CellValue, CellValue]> = [];
  for (let r = 0; r < range.length; r++) {
    const row = range[r] as CellValue[];
    for (let c = 0; c < row.length; c++) {
      const v = row[c] as CellValue;
      if (matchesCriterion(v, criterion)) out.push([v, sumRange[r]?.[c] ?? EMPTY]);
    }
  }
  return out;
};
const isCellValuePairs = isCellValue;

const numbersOnly = (vals: CellValue[]): number[] =>
  vals.flatMap((v) => (v.kind === 'number' ? [v.value] : []));

const logicalValues = (args: FnArg[]): boolean[] | CellValue => {
  const out: boolean[] = [];
  for (const a of args) {
    if (a.kind === 'range') {
      for (const row of a.values)
        for (const v of row) {
          if (v.kind === 'error') return v;
          if (v.kind === 'boolean') out.push(v.value);
          else if (v.kind === 'number') out.push(v.value !== 0);
        }
    } else {
      const b = toBool(a.value);
      if (typeof b === 'string') return err(b as SheetErrorCode);
      out.push(b);
    }
  }
  return out;
};

const vlookup: SheetFn = (args) => {
  const key = scalar(args[0]);
  const table = rangeValues(args[1]);
  if (key.kind === 'error') return key;
  if (!table || args.length < 3) return err('#VALUE!');
  const idx = toNumber(scalar(args[2]));
  if (typeof idx === 'string') return err(idx);
  const col = Math.trunc(idx) - 1;
  if (col < 0) return err('#VALUE!');
  if ((table[0]?.length ?? 0) <= col) return err('#REF!');
  const sortedArg = args[3] ? toBool(scalar(args[3])) : true;
  if (typeof sortedArg === 'string') return err(sortedArg as SheetErrorCode);
  const sameKind = (v: CellValue) => v.kind !== 'empty' && v.kind === key.kind;
  if (!sortedArg) {
    for (const row of table) {
      const v = row[0] as CellValue;
      if (sameKind(v) && compareValues(v, key) === 0) return row[col] ?? EMPTY;
    }
    return err('#N/A');
  }
  let found: CellValue[] | null = null;
  for (const row of table) {
    const v = row[0] as CellValue;
    if (!sameKind(v)) continue;
    if (compareValues(v, key) <= 0) found = row;
    else break;
  }
  return found ? (found[col] ?? EMPTY) : err('#N/A');
};

const textFn =
  (f: (s: string) => CellValue): SheetFn =>
  (args) => {
    const v = scalar(args[0]);
    return v.kind === 'error' ? v : f(toText(v));
  };

/** Spreading a large array into Math.min/max overflows the stack. */
const extreme = (n: readonly number[], pick: (a: number, b: number) => number): number => {
  let m = n[0] as number;
  for (let i = 1; i < n.length; i++) m = pick(m, n[i] as number);
  return m;
};

export const FUNCTIONS: Record<string, SheetFn> = {
  SUM: aggregate((n) => num(sum(n))),
  AVERAGE: aggregate((n) => (n.length ? num(sum(n) / n.length) : err('#DIV/0!'))),
  MIN: aggregate((n) => num(n.length ? extreme(n, Math.min) : 0)),
  MAX: aggregate((n) => num(n.length ? extreme(n, Math.max) : 0)),
  COUNT: (args) => {
    let c = 0;
    for (const a of args) {
      if (a.kind === 'range') {
        for (const row of a.values) for (const v of row) if (v.kind === 'number') c++;
      } else if (a.value.kind === 'number') c++;
    }
    return num(c);
  },
  COUNTA: (args) => {
    let c = 0;
    for (const a of args) {
      if (a.kind === 'range') {
        for (const row of a.values) for (const v of row) if (v.kind !== 'empty') c++;
      } else if (a.value.kind !== 'empty') c++;
    }
    return num(c);
  },
  ROUND: (args) => {
    const e = firstError(args);
    if (e) return e;
    const x = toNumber(scalar(args[0]));
    const d = args[1] ? toNumber(scalar(args[1])) : 0;
    if (typeof x === 'string') return err(x);
    if (typeof d === 'string') return err(d);
    return num(roundTo(x, d));
  },
  ABS: (args) => {
    const x = toNumber(scalar(args[0]));
    return typeof x === 'string' ? err(x) : num(Math.abs(x));
  },
  IF: (args) => {
    const c = toBool(scalar(args[0]));
    if (typeof c === 'string') return err(c as SheetErrorCode);
    if (c) return args[1] ? scalar(args[1]) : bool(true);
    return args[2] ? scalar(args[2]) : bool(false);
  },
  IFERROR: (args) => {
    const v = scalar(args[0]);
    return v.kind === 'error' ? (args[1] ? scalar(args[1]) : EMPTY) : v;
  },
  AND: (args) => {
    const l = logicalValues(args);
    return isCellValue(l) ? l : l.length ? bool(l.every(Boolean)) : err('#VALUE!');
  },
  OR: (args) => {
    const l = logicalValues(args);
    return isCellValue(l) ? l : l.length ? bool(l.some(Boolean)) : err('#VALUE!');
  },
  NOT: (args) => {
    const b = toBool(scalar(args[0]));
    return typeof b === 'string' ? err(b as SheetErrorCode) : bool(!b);
  },
  SUMIF: (args) => {
    const p = matchedPairs(args);
    return isCellValuePairs(p) ? p : num(sum(numbersOnly(p.map(([, s]) => s))));
  },
  COUNTIF: (args) => {
    const p = matchedPairs(args.slice(0, 2));
    return isCellValuePairs(p) ? p : num(p.length);
  },
  AVERAGEIF: (args) => {
    const p = matchedPairs(args);
    if (isCellValuePairs(p)) return p;
    const n = numbersOnly(p.map(([, s]) => s));
    return n.length ? num(sum(n) / n.length) : err('#DIV/0!');
  },
  VLOOKUP: vlookup,
  CONCAT: (args) => {
    const e = firstError(args);
    if (e) return e;
    return str(args.map((a) => toText(scalar(a))).join(''));
  },
  LEN: textFn((s) => num(s.length)),
  UPPER: textFn((s) => str(s.toUpperCase())),
  LOWER: textFn((s) => str(s.toLowerCase())),
  TRIM: textFn((s) => str(s.trim().replace(/\s+/g, ' '))),
  TODAY: (_args, ctx) => num(ctx.today()),
  DATE: (args) => {
    const e = firstError(args);
    if (e) return e;
    const y = toNumber(scalar(args[0]));
    const m = toNumber(scalar(args[1]));
    const d = toNumber(scalar(args[2]));
    if (typeof y === 'string' || typeof m === 'string' || typeof d === 'string')
      return err('#VALUE!');
    const t = Date.UTC(Math.trunc(y), Math.trunc(m) - 1, Math.trunc(d));
    if (Number.isNaN(t)) return err('#VALUE!');
    return num(Math.round(t / 86_400_000) + 25_569);
  },
};
