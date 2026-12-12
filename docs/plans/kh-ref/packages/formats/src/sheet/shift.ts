import { colToLetters, lettersToCol, MAX_COLS, MAX_ROWS } from './addr.js';
import { type Token, tokenize } from './parse.js';

/** A parsed reference endpoint; `row` is null for the column-only ends of `B:B`. */
interface Part {
  absCol: boolean;
  col: number;
  absRow: boolean;
  row: number | null;
}
interface Unit {
  start: number;
  end: number;
  from: Part;
  to: Part | null;
}

const CELL = /^(\$?)([A-Za-z]{1,3})(\$?)(\d{1,7})$/;
const COL_ONLY = /^(\$?)([A-Za-z]{1,3})$/;

const cellPart = (t: string): Part | null => {
  const m = CELL.exec(t);
  return m
    ? {
        absCol: m[1] === '$',
        col: lettersToCol(m[2] as string),
        absRow: m[3] === '$',
        row: Number(m[4]) - 1,
      }
    : null;
};
const colPart = (t: string): Part | null => {
  const m = COL_ONLY.exec(t);
  return m
    ? { absCol: m[1] === '$', col: lettersToCol(m[2] as string), absRow: false, row: null }
    : null;
};

const partText = (p: Part): string =>
  `${p.absCol ? '$' : ''}${colToLetters(p.col)}${p.row === null ? '' : `${p.absRow ? '$' : ''}${p.row + 1}`}`;

const findUnits = (toks: readonly Token[]): Unit[] => {
  const units: Unit[] = [];
  for (let i = 0; i < toks.length; i++) {
    const t = toks[i] as Token;
    if (t.kind !== 'ident' || toks[i + 1]?.kind === 'lparen') continue;
    const colon = toks[i + 1]?.kind === 'colon';
    const next = toks[i + 2];
    const from = cellPart(t.text);
    if (from) {
      const to = colon && next?.kind === 'ident' ? cellPart(next.text) : null;
      if (to && next) {
        units.push({ start: t.start, end: next.end, from, to });
        i += 2;
      } else units.push({ start: t.start, end: t.end, from, to: null });
      continue;
    }
    const fc = colPart(t.text);
    const tc = colon && next?.kind === 'ident' ? colPart(next.text) : null;
    if (fc && tc && next) {
      units.push({ start: t.start, end: next.end, from: fc, to: tc });
      i += 2;
    }
  }
  return units;
};

const rewrite = (input: string, f: (u: Unit) => string | null): string => {
  if (!input.startsWith('=')) return input;
  const body = input.slice(1);
  let toks: Token[];
  try {
    toks = tokenize(body);
  } catch {
    return input;
  }
  let out = '';
  let at = 0;
  for (const u of findUnits(toks)) {
    const r = f(u);
    if (r === null) continue;
    out += body.slice(at, u.start) + r;
    at = u.end;
  }
  return `=${out}${body.slice(at)}`;
};

const REF = '#REF!';

const shiftPart = (p: Part, dRow: number, dCol: number): Part | null => {
  const col = p.absCol ? p.col : p.col + dCol;
  const row = p.row === null ? null : p.absRow ? p.row : p.row + dRow;
  if (col < 0 || col >= MAX_COLS || (row !== null && (row < 0 || row >= MAX_ROWS))) return null;
  return { ...p, col, row };
};

/** Fill/paste: relative references move by the offset, `$` ones stay; leaving the grid gives `#REF!`. */
export const shiftFormula = (input: string, dRow: number, dCol: number): string =>
  rewrite(input, (u) => {
    const a = shiftPart(u.from, dRow, dCol);
    if (!a) return REF;
    if (!u.to) return partText(a);
    const b = shiftPart(u.to, dRow, dCol);
    return b ? `${partText(a)}:${partText(b)}` : REF;
  });

export interface StructureOp {
  axis: 'row' | 'col';
  at: number;
  count: number;
  kind: 'insert' | 'delete';
}

const mapIndex = (op: StructureOp, i: number): number | null => {
  if (op.kind === 'insert') return i >= op.at ? i + op.count : i;
  if (i < op.at) return i;
  return i >= op.at + op.count ? i - op.count : null;
};

const mapSpan = (op: StructureOp, lo: number, hi: number): [number, number] | null => {
  if (op.kind === 'insert') return [mapIndex(op, lo) as number, mapIndex(op, hi) as number];
  const end = op.at + op.count;
  if (lo >= op.at && hi < end) return null;
  const nlo = lo < op.at ? lo : lo < end ? op.at : lo - op.count;
  const nhi = hi < op.at ? hi : hi < end ? op.at - 1 : hi - op.count;
  return [nlo, nhi];
};

const axisOf = (p: Part, axis: 'row' | 'col'): number | null => (axis === 'row' ? p.row : p.col);
const withAxis = (p: Part, axis: 'row' | 'col', v: number): Part =>
  axis === 'row' ? { ...p, row: v } : { ...p, col: v };

/** Row/column insert or delete: references follow their cells, deleted ones become `#REF!`, ranges grow/shrink. */
export const rewriteForStructure = (input: string, op: StructureOp): string =>
  rewrite(input, (u) => {
    const fa = axisOf(u.from, op.axis);
    if (!u.to) {
      if (fa === null) return null;
      const m = mapIndex(op, fa);
      return m === null ? REF : partText(withAxis(u.from, op.axis, m));
    }
    const ta = axisOf(u.to, op.axis);
    if (fa === null || ta === null) return null; // whole-column range: rows don't affect it
    const span = mapSpan(op, Math.min(fa, ta), Math.max(fa, ta));
    if (!span) return REF;
    const [lo, hi] = fa <= ta ? span : [span[1], span[0]];
    return `${partText(withAxis(u.from, op.axis, lo))}:${partText(withAxis(u.to, op.axis, hi))}`;
  });

export { mapIndex };
