// Contract between the sheet engine (packages/formats/src/sheet) and the console UI.
// Both sides build against this file; change it only in coordination.

/** Zero-based cell address. */
export interface CellAddr {
  readonly row: number;
  readonly col: number;
}

export type SheetErrorCode = '#REF!' | '#DIV/0!' | '#VALUE!' | '#NAME?' | '#N/A' | '#CYCLE!';

export type CellValue =
  | { readonly kind: 'empty' }
  | { readonly kind: 'number'; readonly value: number }
  | { readonly kind: 'string'; readonly value: string }
  | { readonly kind: 'boolean'; readonly value: boolean }
  | { readonly kind: 'error'; readonly value: SheetErrorCode };

export type ColumnFormat = 'number' | 'integer' | 'currency' | 'percent' | 'date' | 'text';

export interface ColumnMeta {
  width?: number;
  format?: ColumnFormat;
  /** ISO 4217, only for `currency`; default EUR. */
  currency?: string;
}

/** Per-cell format (wins over the column's); keyed by A1 address in `SheetMeta.cells`. */
export interface CellFormat {
  format?: ColumnFormat;
  /** ISO 4217, only for `currency`; default EUR. */
  currency?: string;
}

/** Contents of the optional `name.sheet.json` sidecar. Unknown fields are kept in `extra`. */
export interface SheetMeta {
  version: 1;
  /** Keyed by column letters ("A", "B", … "AA"). */
  columns: Record<string, ColumnMeta>;
  /** Per-cell formats keyed by A1 address ("B3"); win over the column format. */
  cells?: Record<string, CellFormat>;
  freeze?: { rows?: number; cols?: number };
  extra?: Record<string, unknown>;
}

export interface CellView {
  /** Raw input as stored in the file (canonical: `.` decimal, ISO dates, `,` arg separators). */
  readonly input: string;
  readonly value: CellValue;
  /** Display string in the given locale with column format applied. */
  readonly display: string;
}

export interface SheetModel {
  /** Used range: rows/cols containing any non-empty input. */
  size(): { rows: number; cols: number };
  get(addr: CellAddr): CellView;
  /** Sets canonical input; returns every address whose value changed (incl. addr). */
  set(addr: CellAddr, input: string): CellAddr[];
  /** Batch set (paste, fill) with a single recalculation. */
  setMany(cells: ReadonlyArray<{ addr: CellAddr; input: string }>): CellAddr[];
  insertRows(at: number, count: number): void;
  deleteRows(at: number, count: number): void;
  insertCols(at: number, count: number): void;
  deleteCols(at: number, count: number): void;
  meta(): SheetMeta;
  setColumnMeta(col: number, meta: ColumnMeta | undefined): void;
  /** Sets or (with undefined) clears the cell's own format. */
  setCellFormat(addr: CellAddr, f: CellFormat | undefined): void;
  cellFormat(addr: CellAddr): CellFormat | undefined;
  toCsv(): string;
  /** Sidecar JSON, or null when meta is all defaults. */
  toMetaJson(): string | null;
}

export interface CreateSheetOptions {
  meta?: SheetMeta;
  /** BCP 47 locale for display/input parsing, e.g. "de-DE". */
  locale?: string;
}
