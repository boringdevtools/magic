// Stand-in for the real engine (Part A): literal parsing only, no formulas.
import type {
  CellAddr,
  CellFormat,
  CellValue,
  CellView,
  ColumnMeta,
  SheetEngine,
  SheetMeta,
  SheetModel,
} from './contract';
import { colLetters } from './viewport';

const EMPTY: CellValue = { kind: 'empty' };

export function parseLiteral(s: string): CellValue {
  if (s === '') return EMPTY;
  if (/^-?\d+(\.\d+)?$/.test(s)) return { kind: 'number', value: Number(s) };
  if (s === 'TRUE' || s === 'FALSE') return { kind: 'boolean', value: s === 'TRUE' };
  return { kind: 'string', value: s };
}

function csvCell(s: string): string {
  return /[",\n\r]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
}

export function createFakeSheet(initial: string[][], meta?: SheetMeta): SheetModel {
  let grid = initial.map((r) => [...r]);
  let m: SheetMeta = meta ?? { version: 1, columns: {} };

  const read = (a: CellAddr): string => grid[a.row]?.[a.col] ?? '';
  const write = (a: CellAddr, input: string): void => {
    while (grid.length <= a.row) grid.push([]);
    const row = grid[a.row] as string[];
    while (row.length <= a.col) row.push('');
    row[a.col] = input;
  };

  return {
    size() {
      let rows = 0;
      let cols = 0;
      for (let r = 0; r < grid.length; r++) {
        const row = grid[r] as string[];
        for (let c = 0; c < row.length; c++) {
          if (row[c] !== '') {
            rows = r + 1;
            cols = Math.max(cols, c + 1);
          }
        }
      }
      return { rows, cols };
    },
    get(addr): CellView {
      const input = read(addr);
      const value = parseLiteral(input);
      const fmt = m.cells?.[`${colLetters(addr.col)}${addr.row + 1}`]?.format;
      const display =
        fmt === 'percent' && value.kind === 'number' ? `${value.value * 100}%` : input;
      return { input, value, display };
    },
    set(addr, input) {
      write(addr, input);
      return [addr];
    },
    setMany(cells) {
      for (const c of cells) write(c.addr, c.input);
      return cells.map((c) => c.addr);
    },
    insertRows(at, count) {
      grid.splice(at, 0, ...Array.from({ length: count }, () => [] as string[]));
    },
    deleteRows(at, count) {
      grid.splice(at, count);
    },
    insertCols(at, count) {
      grid = grid.map((r) => {
        const row = [...r];
        if (row.length > at) row.splice(at, 0, ...new Array<string>(count).fill(''));
        return row;
      });
    },
    deleteCols(at, count) {
      for (const r of grid) r.splice(at, count);
    },
    meta: () => m,
    setColumnMeta(col, cm: ColumnMeta | undefined) {
      const columns = { ...m.columns };
      const key = colLetters(col);
      if (cm) columns[key] = cm;
      else delete columns[key];
      m = { ...m, columns };
    },
    setCellFormat(addr, f: CellFormat | undefined) {
      const key = `${colLetters(addr.col)}${addr.row + 1}`;
      const cells = { ...m.cells };
      if (f) cells[key] = f;
      else delete cells[key];
      m = { ...m, cells };
    },
    cellFormat: (addr) => m.cells?.[`${colLetters(addr.col)}${addr.row + 1}`],
    toCsv() {
      const rows = grid.map((r) => r.map(csvCell).join(','));
      while (rows.length && rows[rows.length - 1]?.replace(/,/g, '') === '') rows.pop();
      return rows.join('\n');
    },
    toMetaJson() {
      return Object.keys(m.columns).length || Object.keys(m.cells ?? {}).length || m.freeze
        ? JSON.stringify(m)
        : null;
    },
  };
}

export function parseCsvRows(csv: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let cell = '';
  let q = false;
  for (let i = 0; i < csv.length; i++) {
    const ch = csv[i] as string;
    if (q) {
      if (ch === '"' && csv[i + 1] === '"') {
        cell += '"';
        i++;
      } else if (ch === '"') q = false;
      else cell += ch;
    } else if (ch === '"') q = true;
    else if (ch === ',') {
      row.push(cell);
      cell = '';
    } else if (ch === '\n' || ch === '\r') {
      if (ch === '\r' && csv[i + 1] === '\n') i++;
      row.push(cell);
      rows.push(row);
      row = [];
      cell = '';
    } else cell += ch;
  }
  if (cell !== '' || row.length) {
    row.push(cell);
    rows.push(row);
  }
  return rows;
}

/** Tiny de-DE aware engine stand-in for tests and local development. */
export const fakeEngine: SheetEngine = {
  createSheet: (csv, opts) => createFakeSheet(parseCsvRows(csv), opts?.meta),
  parseSheetMeta(json) {
    try {
      return json ? (JSON.parse(json) as SheetMeta) : { version: 1, columns: {} };
    } catch {
      return { version: 1, columns: {} };
    }
  },
  fromLocalInput(text, locale) {
    if (!locale.startsWith('de') || text.startsWith('=')) return { input: text };
    const pct = /^(-?[\d.]*,?\d+)%$/.exec(text);
    if (pct)
      return {
        input: String(Number((pct[1] as string).replace(/\./g, '').replace(',', '.')) / 100),
        format: 'percent',
      };
    if (/^-?\d{1,3}(\.\d{3})*(,\d+)?$|^-?\d+(,\d+)?$/.test(text))
      return { input: text.replace(/\./g, '').replace(',', '.') };
    const d = /^(\d{2})\.(\d{2})\.(\d{4})$/.exec(text);
    if (d) return { input: `${d[3]}-${d[2]}-${d[1]}`, format: 'date' };
    return { input: text };
  },
  toLocalInput: (input) => input,
  shiftFormula(input, dRow, dCol) {
    return input.replace(
      /(\$?)([A-Z]+)(\$?)(\d+)/g,
      (_m, ac: string, col: string, ar: string, row: string) => {
        let c = 0;
        for (const ch of col) c = c * 26 + (ch.charCodeAt(0) - 64);
        const nc = ac ? c : c + dCol;
        const nr = ar ? Number(row) : Number(row) + dRow;
        if (nc < 1 || nr < 1) return '#REF!';
        return `${ac}${ac ? col : colLetters(nc - 1)}${ar}${nr}`;
      },
    );
  },
  formatValue(v, meta) {
    if (v.kind === 'empty') return '';
    if (v.kind === 'number' && meta?.format === 'percent') return `${v.value * 100}%`;
    return String(v.kind === 'boolean' ? String(v.value).toUpperCase() : v.value);
  },
};
