import type { RangeRef } from './addr.js';
import { type EvalCtx, type FnArg, FUNCTIONS } from './functions.js';
import { type Expr, rangeOf } from './parse.js';
import type { CellAddr, CellValue } from './types.js';
import { bool, compareValues, err, num, str, toNumber, toText } from './values.js';

export type ReadCell = (a: CellAddr) => CellValue;
export type ReadRange = (r: RangeRef) => CellValue[][];

const looseCompare = (a: CellValue, b: CellValue): number => {
  // Empty takes the type of the other side (Sheets: blank = 0 = "" = FALSE).
  if (a.kind === 'empty' && b.kind !== 'empty')
    a = b.kind === 'number' ? num(0) : b.kind === 'string' ? str('') : bool(false);
  else if (b.kind === 'empty' && a.kind !== 'empty')
    b = a.kind === 'number' ? num(0) : a.kind === 'string' ? str('') : bool(false);
  return compareValues(a, b);
};

const arith = (op: string, l: CellValue, r: CellValue): CellValue => {
  if (l.kind === 'error') return l;
  if (r.kind === 'error') return r;
  const a = toNumber(l);
  if (typeof a === 'string') return err(a);
  const b = toNumber(r);
  if (typeof b === 'string') return err(b);
  switch (op) {
    case '+':
      return num(a + b);
    case '-':
      return num(a - b);
    case '*':
      return num(a * b);
    case '/':
      return b === 0 ? err('#DIV/0!') : num(a / b);
    default: {
      const p = a ** b;
      return Number.isFinite(p) ? num(p) : err(Number.isNaN(p) ? '#VALUE!' : '#DIV/0!');
    }
  }
};

export const evaluate = (
  e: Expr,
  read: ReadCell,
  readRange: ReadRange,
  ctx: EvalCtx,
): CellValue => {
  const ev = (x: Expr): CellValue => evaluate(x, read, readRange, ctx);
  switch (e.type) {
    case 'num':
      return num(e.value);
    case 'str':
      return str(e.value);
    case 'bool':
      return bool(e.value);
    case 'error':
      return err(e.code);
    case 'ref':
      return read(e.addr);
    case 'range':
      return err('#VALUE!');
    case 'percent': {
      const v = ev(e.arg);
      if (v.kind === 'error') return v;
      const n = toNumber(v);
      return typeof n === 'string' ? err(n) : num(n / 100);
    }
    case 'unary': {
      const v = ev(e.arg);
      if (v.kind === 'error') return v;
      const n = toNumber(v);
      return typeof n === 'string' ? err(n) : num(e.op === '-' ? -n : n);
    }
    case 'binary': {
      const l = ev(e.left);
      const r = ev(e.right);
      switch (e.op) {
        case '&':
          return l.kind === 'error' ? l : r.kind === 'error' ? r : str(toText(l) + toText(r));
        case '=':
        case '<>':
        case '<':
        case '<=':
        case '>':
        case '>=': {
          if (l.kind === 'error') return l;
          if (r.kind === 'error') return r;
          const c = looseCompare(l, r);
          return bool(
            e.op === '='
              ? c === 0
              : e.op === '<>'
                ? c !== 0
                : e.op === '<'
                  ? c < 0
                  : e.op === '<='
                    ? c <= 0
                    : e.op === '>'
                      ? c > 0
                      : c >= 0,
          );
        }
        default:
          return arith(e.op, l, r);
      }
    }
    case 'call': {
      const fn = FUNCTIONS[e.name];
      if (!fn) return err('#NAME?');
      const args: FnArg[] = e.args.map((a) =>
        a.type === 'range'
          ? { kind: 'range', values: readRange(rangeOf(a)) }
          : a.type === 'ref'
            ? { kind: 'range', values: [[read(a.addr)]] }
            : { kind: 'value', value: ev(a) },
      );
      return fn(args, ctx);
    }
  }
};
