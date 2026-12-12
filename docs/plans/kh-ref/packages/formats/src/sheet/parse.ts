import { lettersToCol, MAX_ROWS, parseA1, type RangeRef } from './addr.js';
import type { CellAddr, SheetErrorCode } from './types.js';

export interface CellRef {
  readonly addr: CellAddr;
  readonly absRow: boolean;
  readonly absCol: boolean;
}

export type BinaryOp = '+' | '-' | '*' | '/' | '^' | '&' | '=' | '<>' | '<' | '<=' | '>' | '>=';

export type Expr =
  | { readonly type: 'num'; readonly value: number }
  | { readonly type: 'str'; readonly value: string }
  | { readonly type: 'bool'; readonly value: boolean }
  | ({ readonly type: 'ref' } & CellRef)
  | {
      readonly type: 'range';
      readonly from: CellRef;
      readonly to: CellRef;
      readonly wholeCol: boolean;
    }
  | { readonly type: 'unary'; readonly op: '-' | '+'; readonly arg: Expr }
  | { readonly type: 'binary'; readonly op: BinaryOp; readonly left: Expr; readonly right: Expr }
  | { readonly type: 'percent'; readonly arg: Expr }
  | { readonly type: 'call'; readonly name: string; readonly args: readonly Expr[] }
  | { readonly type: 'error'; readonly code: SheetErrorCode };

export type TokenKind =
  | 'num'
  | 'str'
  | 'ident'
  | 'op'
  | 'lparen'
  | 'rparen'
  | 'comma'
  | 'colon'
  | 'error';
export interface Token {
  readonly kind: TokenKind;
  readonly text: string;
  readonly start: number;
  readonly end: number;
}

class SyntaxFail extends Error {
  constructor(readonly code: SheetErrorCode) {
    super(code);
  }
}

const NUMBER = /(\d+\.?\d*|\.\d+)(e[+-]?\d+)?/iy;
const IDENT = /[$A-Za-z_][$A-Za-z0-9_.]*/y;
const ERR_STICKY = /#(REF!|DIV\/0!|VALUE!|NAME\?|N\/A|CYCLE!)/y;

/** Positional tokens; shared with the reference rewriter. Throws `SyntaxFail`-free: bad input becomes a 'bad' op. */
export const tokenize = (src: string): Token[] => {
  const out: Token[] = [];
  let i = 0;
  while (i < src.length) {
    const c = src[i] as string;
    if (c === ' ' || c === '\t' || c === '\n' || c === '\r') {
      i++;
      continue;
    }
    const code = c.charCodeAt(0);
    const isDigit = code >= 48 && code <= 57;
    NUMBER.lastIndex = i;
    const num = isDigit || c === '.' ? NUMBER.exec(src) : null;
    ERR_STICKY.lastIndex = i;
    const errLit = c === '#' ? ERR_STICKY.exec(src) : null;
    IDENT.lastIndex = i;
    const id = !isDigit && c !== '#' ? IDENT.exec(src) : null;
    if (c === '"') {
      let j = i + 1;
      let s = '';
      let closed = false;
      while (j < src.length) {
        if (src[j] === '"') {
          if (src[j + 1] === '"') {
            s += '"';
            j += 2;
            continue;
          }
          closed = true;
          j++;
          break;
        }
        s += src[j];
        j++;
      }
      if (!closed) throw new SyntaxFail('#VALUE!');
      out.push({ kind: 'str', text: s, start: i, end: j });
      i = j;
    } else if (num) {
      out.push({ kind: 'num', text: num[0], start: i, end: i + num[0].length });
      i += num[0].length;
    } else if (errLit) {
      out.push({ kind: 'error', text: errLit[0], start: i, end: i + errLit[0].length });
      i += errLit[0].length;
    } else if (id) {
      out.push({ kind: 'ident', text: id[0], start: i, end: i + id[0].length });
      i += id[0].length;
    } else if (c === '(') out.push({ kind: 'lparen', text: c, start: i, end: ++i });
    else if (c === ')') out.push({ kind: 'rparen', text: c, start: i, end: ++i });
    else if (c === ',') out.push({ kind: 'comma', text: c, start: i, end: ++i });
    else if (c === ':') out.push({ kind: 'colon', text: c, start: i, end: ++i });
    else if (c === '<' || c === '>') {
      const two = src.slice(i, i + 2);
      const t = two === '<=' || two === '>=' || two === '<>' ? two : c;
      out.push({ kind: 'op', text: t, start: i, end: i + t.length });
      i += t.length;
    } else if ('+-*/^&=%'.includes(c)) out.push({ kind: 'op', text: c, start: i, end: ++i });
    else throw new SyntaxFail('#VALUE!');
  }
  return out;
};

const CELL = /^(\$?)([A-Za-z]{1,3})(\$?)(\d{1,7})$/;
const COLUMN = /^\$?[A-Za-z]{1,3}$/;

export const toCellRef = (text: string): CellRef | null => {
  const m = CELL.exec(text);
  if (!m) return null;
  const addr = parseA1(text);
  return addr ? { addr, absCol: m[1] === '$', absRow: m[3] === '$' } : null;
};

class Parser {
  private pos = 0;
  constructor(private readonly toks: readonly Token[]) {}

  private peek(): Token | undefined {
    return this.toks[this.pos];
  }
  private opIs(...ops: string[]): boolean {
    const t = this.peek();
    return !!t && t.kind === 'op' && ops.includes(t.text);
  }

  parseAll(): Expr {
    if (this.toks.length === 0) throw new SyntaxFail('#VALUE!');
    const e = this.comparison();
    if (this.pos < this.toks.length) throw new SyntaxFail('#VALUE!');
    return e;
  }

  private comparison(): Expr {
    let left = this.concat();
    while (this.opIs('=', '<>', '<', '<=', '>', '>=')) {
      const op = (this.toks[this.pos++] as Token).text as BinaryOp;
      left = { type: 'binary', op, left, right: this.concat() };
    }
    return left;
  }
  private concat(): Expr {
    let left = this.additive();
    while (this.opIs('&')) {
      this.pos++;
      left = { type: 'binary', op: '&', left, right: this.additive() };
    }
    return left;
  }
  private additive(): Expr {
    let left = this.multiplicative();
    while (this.opIs('+', '-')) {
      const op = (this.toks[this.pos++] as Token).text as BinaryOp;
      left = { type: 'binary', op, left, right: this.multiplicative() };
    }
    return left;
  }
  private multiplicative(): Expr {
    let left = this.power();
    while (this.opIs('*', '/')) {
      const op = (this.toks[this.pos++] as Token).text as BinaryOp;
      left = { type: 'binary', op, left, right: this.power() };
    }
    return left;
  }
  // Right-associative; unary binds tighter than ^ (Sheets: -2^2 = 4).
  private power(): Expr {
    const left = this.unary();
    if (this.opIs('^')) {
      this.pos++;
      return { type: 'binary', op: '^', left, right: this.power() };
    }
    return left;
  }
  private unary(): Expr {
    if (this.opIs('-', '+')) {
      const op = (this.toks[this.pos++] as Token).text as '-' | '+';
      return { type: 'unary', op, arg: this.unary() };
    }
    return this.postfix();
  }
  private postfix(): Expr {
    let e = this.primary();
    while (this.opIs('%')) {
      this.pos++;
      e = { type: 'percent', arg: e };
    }
    return e;
  }

  private primary(): Expr {
    const t = this.toks[this.pos++];
    if (!t) throw new SyntaxFail('#VALUE!');
    switch (t.kind) {
      case 'num':
        return { type: 'num', value: Number(t.text) };
      case 'str':
        return { type: 'str', value: t.text };
      case 'error':
        return { type: 'error', code: t.text as SheetErrorCode };
      case 'lparen': {
        const e = this.comparison();
        this.expect('rparen');
        return e;
      }
      case 'ident':
        return this.identifier(t);
      default:
        throw new SyntaxFail('#VALUE!');
    }
  }

  private expect(kind: TokenKind): void {
    const t = this.toks[this.pos++];
    if (!t || t.kind !== kind) throw new SyntaxFail('#VALUE!');
  }

  private identifier(t: Token): Expr {
    if (this.peek()?.kind === 'lparen') {
      this.pos++;
      const args: Expr[] = [];
      if (this.peek()?.kind === 'rparen') this.pos++;
      else {
        for (;;) {
          args.push(this.comparison());
          const n = this.toks[this.pos++];
          if (n?.kind === 'rparen') break;
          if (n?.kind !== 'comma') throw new SyntaxFail('#VALUE!');
        }
      }
      return { type: 'call', name: t.text.toUpperCase(), args };
    }
    const upper = t.text.toUpperCase();
    const from = toCellRef(t.text);
    if (this.peek()?.kind === 'colon') {
      const next = this.toks[this.pos + 1];
      if (from && next?.kind === 'ident') {
        const to = toCellRef(next.text);
        if (to) {
          this.pos += 2;
          return { type: 'range', from, to, wholeCol: false };
        }
      }
      if (COLUMN.test(t.text) && next?.kind === 'ident' && COLUMN.test(next.text)) {
        this.pos += 2;
        const c1 = lettersToCol(t.text.replace('$', ''));
        const c2 = lettersToCol(next.text.replace('$', ''));
        return {
          type: 'range',
          from: { addr: { row: 0, col: c1 }, absRow: true, absCol: t.text.startsWith('$') },
          to: {
            addr: { row: MAX_ROWS - 1, col: c2 },
            absRow: true,
            absCol: next.text.startsWith('$'),
          },
          wholeCol: true,
        };
      }
      throw new SyntaxFail('#VALUE!');
    }
    if (from) return { type: 'ref', ...from };
    if (upper === 'TRUE') return { type: 'bool', value: true };
    if (upper === 'FALSE') return { type: 'bool', value: false };
    throw new SyntaxFail('#NAME?');
  }
}

/** Parses a formula body (without the leading `=`). Never throws. */
export const parseFormula = (src: string): Expr => {
  try {
    return new Parser(tokenize(src)).parseAll();
  } catch (e) {
    if (e instanceof SyntaxFail) return { type: 'error', code: e.code };
    // Pathologically nested input exhausts the stack in the recursive descent.
    if (e instanceof RangeError) return { type: 'error', code: '#VALUE!' };
    throw e;
  }
};

/** Normalised (min/max) range of a range node. */
export const rangeOf = (e: Extract<Expr, { type: 'range' }>): RangeRef => ({
  from: {
    row: Math.min(e.from.addr.row, e.to.addr.row),
    col: Math.min(e.from.addr.col, e.to.addr.col),
  },
  to: {
    row: Math.max(e.from.addr.row, e.to.addr.row),
    col: Math.max(e.from.addr.col, e.to.addr.col),
  },
  wholeCol: e.wholeCol,
});

export const formulaRefs = (e: Expr): Array<CellAddr | RangeRef> => {
  const out: Array<CellAddr | RangeRef> = [];
  const walk = (n: Expr): void => {
    switch (n.type) {
      case 'ref':
        out.push(n.addr);
        break;
      case 'range':
        out.push(rangeOf(n));
        break;
      case 'unary':
      case 'percent':
        walk(n.arg);
        break;
      case 'binary':
        walk(n.left);
        walk(n.right);
        break;
      case 'call':
        for (const a of n.args) walk(a);
        break;
      default:
        break;
    }
  };
  walk(e);
  return out;
};

export const isRange = (r: CellAddr | RangeRef): r is RangeRef => 'from' in r;
