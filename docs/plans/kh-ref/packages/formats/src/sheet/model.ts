import { cellKey, colToLetters, keyToAddr, lettersToCol, MAX_COLS, type RangeRef } from './addr.js';
import { emitCsv, parseCsvDoc, type RowRec } from './csv-io.js';
import { evaluate } from './eval.js';
import type { EvalCtx } from './functions.js';
import { DepGraph } from './graph.js';
import { formatValue } from './locale.js';
import { defaultMeta, serializeSheetMeta } from './meta.js';
import { type Expr, formulaRefs, parseFormula } from './parse.js';
import { mapIndex, rewriteForStructure, type StructureOp } from './shift.js';
import type {
  CellAddr,
  CellFormat,
  CellValue,
  CellView,
  ColumnMeta,
  CreateSheetOptions,
  SheetMeta,
  SheetModel,
} from './types.js';
import { dateToSerial, EMPTY, err, parseLiteral } from './values.js';

interface FormulaCell {
  expr: Expr;
  value: CellValue;
}

const ISO_DATE = /^\d{4}-\d{2}-\d{2}$/;
const MAX_RANGE_COLS = 1024;

const sameValue = (a: CellValue, b: CellValue): boolean =>
  a.kind === b.kind && (a.kind === 'empty' || a.value === (b as typeof a).value);

const todaySerial = (): number => {
  const d = new Date();
  return dateToSerial(d.getFullYear(), d.getMonth() + 1, d.getDate()) ?? 0;
};

export const createSheet = (csv: string, opts: CreateSheetOptions = {}): SheetModel => {
  const locale = opts.locale ?? 'en-US';
  const doc = parseCsvDoc(csv);
  const rows: RowRec[] = doc.rows;
  const trailingNewline = doc.trailingNewline;
  const eol = doc.eol;
  let meta: SheetMeta = opts.meta ?? defaultMeta();
  let graph = new DepGraph();
  const formulas = new Map<number, FormulaCell>();
  const ctx: EvalCtx = { today: todaySerial };

  let usedRows = 0;
  let usedCols = 0;
  let sizeDirty = true;

  const recomputeSize = (): void => {
    usedRows = 0;
    usedCols = 0;
    for (let i = rows.length - 1; i >= 0; i--) {
      const cells = (rows[i] as RowRec).cells;
      let last = cells.length - 1;
      while (last >= 0 && cells[last] === '') last--;
      if (last >= 0) {
        if (usedRows === 0) usedRows = i + 1;
        if (last + 1 > usedCols) usedCols = last + 1;
      }
    }
    sizeDirty = false;
  };
  const ensureSize = (): void => {
    if (sizeDirty) recomputeSize();
  };

  const readCell = (a: CellAddr): CellValue => {
    const f = formulas.get(cellKey(a));
    if (f) return f.value;
    const row = rows[a.row];
    const input = row?.cells[a.col];
    if (!row || !input) return EMPTY;
    let cache = row.vals;
    if (!cache) {
      cache = [];
      row.vals = cache;
    }
    let v = cache[a.col];
    if (!v) {
      v = parseLiteral(input);
      cache[a.col] = v;
    }
    return v;
  };

  const readRange = (r: RangeRef): CellValue[][] => {
    ensureSize();
    const r1 = Math.max(r.from.row, Math.min(r.to.row, usedRows - 1));
    const c1 = Math.min(r.to.col, r.from.col + MAX_RANGE_COLS - 1);
    const out: CellValue[][] = [];
    for (let y = r.from.row; y <= r1; y++) {
      const row: CellValue[] = [];
      for (let x = r.from.col; x <= c1; x++) row.push(readCell({ row: y, col: x }));
      out.push(row);
    }
    return out;
  };

  const register = (key: number, input: string): void => {
    const expr = parseFormula(input.slice(1));
    graph.setDeps(key, formulaRefs(expr));
    formulas.set(key, { expr, value: EMPTY });
  };
  const unregister = (key: number): void => {
    if (formulas.delete(key)) graph.clear(key);
  };

  const recalc = (seeds: number[]): CellAddr[] => {
    const order = graph.dependentsOf(seeds);
    const seedSet = new Set(seeds);
    const changed: CellAddr[] = [];
    for (const n of order) {
      const f = formulas.get(n);
      const isSeed = seedSet.has(n);
      if (!f) {
        if (isSeed) changed.push(keyToAddr(n));
        continue;
      }
      const next = graph.cyclic(n) ? err('#CYCLE!') : evaluate(f.expr, readCell, readRange, ctx);
      const prev = f.value;
      f.value = next;
      if (isSeed || !sameValue(prev, next)) changed.push(keyToAddr(n));
    }
    return changed;
  };

  const rebuild = (): void => {
    formulas.clear();
    graph = new DepGraph();
    const keys: number[] = [];
    for (let r = 0; r < rows.length; r++) {
      const cells = (rows[r] as RowRec).cells;
      for (let c = 0; c < cells.length; c++) {
        const input = cells[c] as string;
        if (input.charCodeAt(0) === 61) {
          const key = cellKey({ row: r, col: c });
          register(key, input);
          keys.push(key);
        }
      }
    }
    sizeDirty = true;
    recalc(keys);
  };

  /** Writes one cell without recalculating; returns its graph key. */
  const write = (addr: CellAddr, input: string): number => {
    if (addr.row < 0 || addr.col < 0 || addr.col >= MAX_COLS)
      throw new RangeError('cell out of range');
    const key = cellKey(addr);
    let row = rows[addr.row];
    if (!row) {
      if (input === '') return key;
      while (rows.length <= addr.row) rows.push({ cells: [], raw: null, eol: '' });
      row = rows[addr.row] as RowRec;
    }
    const cells = row.cells;
    const prev = cells[addr.col] ?? '';
    if (prev === input) return key;
    if (addr.col >= cells.length) while (cells.length <= addr.col) cells.push('');
    cells[addr.col] = input;
    row.raw = null;
    if (row.vals) row.vals[addr.col] = undefined;
    if (input.charCodeAt(0) === 61) register(key, input);
    else unregister(key);
    if (!sizeDirty) {
      if (input !== '') {
        if (addr.row + 1 > usedRows) usedRows = addr.row + 1;
        if (addr.col + 1 > usedCols) usedCols = addr.col + 1;
      } else if (addr.row === usedRows - 1 || addr.col === usedCols - 1) sizeDirty = true;
    }
    return key;
  };

  const columnMeta = (col: number): ColumnMeta | undefined => meta.columns[colToLetters(col)];

  const cellKeyOf = (a: CellAddr): string => `${colToLetters(a.col)}${a.row + 1}`;

  /** Cell formats follow their cells; those on deleted rows/columns are dropped. */
  const shiftCellFormats = (op: StructureOp): void => {
    if (!meta.cells) return;
    const cells: Record<string, CellFormat> = {};
    for (const [k, v] of Object.entries(meta.cells)) {
      const m = /^([A-Z]+)(\d+)$/.exec(k);
      if (!m) continue;
      const row = Number(m[2]) - 1;
      const col = lettersToCol(m[1] as string);
      const n = mapIndex(op, op.axis === 'row' ? row : col);
      if (n === null) continue;
      cells[op.axis === 'row' ? `${m[1]}${n + 1}` : `${colToLetters(n)}${m[2]}`] = v;
    }
    meta = { ...meta, cells };
  };

  const applyStructure = (op: StructureOp): void => {
    if (op.count <= 0 || op.at < 0) return;
    if (op.axis === 'row') {
      if (op.kind === 'insert') {
        if (op.at < rows.length)
          rows.splice(
            op.at,
            0,
            ...Array.from({ length: op.count }, (): RowRec => ({ cells: [], raw: null, eol: '' })),
          );
      } else if (op.at < rows.length) rows.splice(op.at, op.count);
    } else {
      for (const row of rows) {
        if (row.cells.length <= op.at) continue;
        if (op.kind === 'insert')
          row.cells.splice(op.at, 0, ...new Array<string>(op.count).fill(''));
        else row.cells.splice(op.at, op.count);
        row.raw = null;
        row.vals = undefined;
      }
      const columns: Record<string, ColumnMeta> = {};
      for (const [k, v] of Object.entries(meta.columns)) {
        const i = lettersToCol(k);
        const m =
          op.kind === 'insert'
            ? i >= op.at
              ? i + op.count
              : i
            : i < op.at
              ? i
              : i >= op.at + op.count
                ? i - op.count
                : -1;
        if (m >= 0) columns[colToLetters(m)] = v;
      }
      meta = { ...meta, columns };
    }
    shiftCellFormats(op);
    for (const row of rows) {
      const cells = row.cells;
      for (let c = 0; c < cells.length; c++) {
        const input = cells[c] as string;
        if (input.charCodeAt(0) !== 61) continue;
        const next = rewriteForStructure(input, op);
        if (next !== input) {
          cells[c] = next;
          row.raw = null;
        }
      }
    }
    rebuild();
  };

  rebuild();

  return {
    size() {
      ensureSize();
      return { rows: usedRows, cols: usedCols };
    },
    get(addr) {
      const input = rows[addr.row]?.cells[addr.col] ?? '';
      const value = readCell(addr);
      const cf = meta.cells?.[cellKeyOf(addr)];
      let cm = cf?.format ? cf : columnMeta(addr.col);
      if (!cm?.format && value.kind === 'number' && ISO_DATE.test(input))
        cm = { ...cm, format: 'date' };
      const view: CellView = { input, value, display: formatValue(value, cm, locale) };
      return view;
    },
    set(addr, input) {
      return recalc([write(addr, input)]);
    },
    setMany(cells) {
      return recalc(cells.map((c) => write(c.addr, c.input)));
    },
    insertRows: (at, count) => applyStructure({ axis: 'row', at, count, kind: 'insert' }),
    deleteRows: (at, count) => applyStructure({ axis: 'row', at, count, kind: 'delete' }),
    insertCols: (at, count) => applyStructure({ axis: 'col', at, count, kind: 'insert' }),
    deleteCols: (at, count) => applyStructure({ axis: 'col', at, count, kind: 'delete' }),
    meta: () => meta,
    setColumnMeta(col, m) {
      const key = colToLetters(col);
      const columns = { ...meta.columns };
      if (!m || Object.keys(m).length === 0) delete columns[key];
      else columns[key] = { ...m };
      meta = { ...meta, columns };
    },
    setCellFormat(addr, f) {
      const key = cellKeyOf(addr);
      const cells = { ...meta.cells };
      if (!f || Object.keys(f).length === 0) delete cells[key];
      else cells[key] = { ...f };
      const { cells: _old, ...rest } = meta;
      meta = Object.keys(cells).length ? { ...rest, cells } : rest;
    },
    cellFormat: (addr) => meta.cells?.[cellKeyOf(addr)],
    toCsv: () => emitCsv(rows, trailingNewline, eol),
    toMetaJson: () => serializeSheetMeta(meta),
  };
};
