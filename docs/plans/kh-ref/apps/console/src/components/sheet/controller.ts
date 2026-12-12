import { signal } from '@preact/signals';
import { parseTsv, selectionInputs, selectionToTsv } from './clipboard';
import type {
  CellAddr,
  CellFormat,
  ColumnFormat,
  SheetEngine,
  SheetMeta,
  SheetModel,
} from './contract';
import { History } from './history';
import { type Bounds, type KeyInput, rectOf, reduceKey, type Selection, single } from './selection';
import { colLetters, DEFAULT_COL_W, MIN_COL_W } from './viewport';

export interface EditState {
  draft: string;
  /** Editing happens in the formula bar rather than in the cell. */
  fromBar: boolean;
}

type CellChange = { addr: CellAddr; before: string; after: string };
type Snapshot = { csv: string; meta: SheetMeta };
/** Per-cell format set by the same edit (typed/pasted/filled); undone together with the cells. */
type FormatChange = {
  addr: CellAddr;
  before: CellFormat | undefined;
  after: CellFormat | undefined;
};
/** Wanted cell format; `undefined` clears the cell's own format. */
export type FormatSet = { addr: CellAddr; format: CellFormat | undefined };
type Entry =
  | { kind: 'cells'; changes: CellChange[]; formats: FormatChange[] }
  | { kind: 'snapshot'; before: Snapshot; after: Snapshot };

export interface KeyEvent extends KeyInput {
  alt: boolean;
}

export type Move = 'down' | 'up' | 'right' | 'left' | 'none';
export type Axis = 'row' | 'col';

const MOVE_KEY: Record<Exclude<Move, 'none'>, KeyInput> = {
  down: { key: 'Enter', shift: false, mod: false },
  up: { key: 'Enter', shift: true, mod: false },
  right: { key: 'Tab', shift: false, mod: false },
  left: { key: 'Tab', shift: true, mod: false },
};

const sameFormat = (a: CellFormat | undefined, b: CellFormat | undefined): boolean =>
  a?.format === b?.format && a?.currency === b?.currency;

export class SheetController {
  model: SheetModel;
  readonly rev = signal(0);
  readonly sel = signal<Selection>(single({ row: 0, col: 0 }));
  readonly edit = signal<EditState | null>(null);
  /** Set by the grid so edit end can hand focus back. */
  focusGrid: () => void = () => {};
  onSave: (csv: string, metaJson: string | null) => void;
  private readonly history = new History<Entry>(200);
  private clip: {
    tsv: string;
    origin: CellAddr;
    inputs: string[][];
    formats: (CellFormat | undefined)[][];
  } | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    private readonly engine: SheetEngine,
    private readonly locale: string,
    csv: string,
    metaJson: string | null,
    onSave: (csv: string, metaJson: string | null) => void,
    readonly readOnly = false,
    private readonly debounceMs = 800,
  ) {
    this.onSave = onSave;
    this.model = engine.createSheet(csv, { meta: engine.parseSheetMeta(metaJson), locale });
  }

  // ---- layout helpers
  bounds(): Bounds {
    const used = this.model.size();
    return {
      rows: Math.max(used.rows + 50, 100),
      cols: used.cols + 26,
      used,
      isEmpty: (a) => this.model.get(a).input === '',
    };
  }

  colWidth(col: number): number {
    return this.model.meta().columns[colLetters(col)]?.width ?? DEFAULT_COL_W;
  }

  colWidths(): number[] {
    const n = this.bounds().cols;
    const out = new Array<number>(n);
    for (let c = 0; c < n; c++) out[c] = this.colWidth(c);
    return out;
  }

  // ---- change plumbing
  private bump(): void {
    this.rev.value++;
    if (this.timer) clearTimeout(this.timer);
    this.timer = setTimeout(() => this.flush(), this.debounceMs);
  }

  /** Unsaved work: a debounced save is queued or a cell is being edited. */
  get isDirty(): boolean {
    return this.timer !== null || this.edit.peek() !== null;
  }

  flush(): void {
    if (!this.timer) return;
    clearTimeout(this.timer);
    this.timer = null;
    this.onSave(this.model.toCsv(), this.model.toMetaJson());
  }

  private snapshot(): Snapshot {
    return { csv: this.model.toCsv(), meta: structuredClone(this.model.meta()) };
  }

  private restore(s: Snapshot): void {
    this.model = this.engine.createSheet(s.csv, {
      meta: structuredClone(s.meta),
      locale: this.locale,
    });
  }

  apply(
    cells: ReadonlyArray<{ addr: CellAddr; input: string }>,
    formats: ReadonlyArray<FormatSet> = [],
  ): void {
    if (this.readOnly) return;
    const changes: CellChange[] = [];
    for (const c of cells) {
      const before = this.model.get(c.addr).input;
      if (before !== c.input) changes.push({ addr: c.addr, before, after: c.input });
    }
    const fmts: FormatChange[] = [];
    for (const f of formats) {
      const before = this.model.cellFormat(f.addr);
      if (sameFormat(before, f.format)) continue;
      fmts.push({ addr: f.addr, before, after: f.format });
    }
    if (!changes.length && !fmts.length) return;
    if (changes.length) this.model.setMany(changes.map((c) => ({ addr: c.addr, input: c.after })));
    for (const f of fmts) this.model.setCellFormat(f.addr, f.after);
    this.history.push({ kind: 'cells', changes, formats: fmts });
    this.bump();
  }

  private structural(fn: () => void): void {
    if (this.readOnly) return;
    const before = this.snapshot();
    fn();
    this.history.push({ kind: 'snapshot', before, after: this.snapshot() });
    this.bump();
  }

  undo(): void {
    this.replay(this.history.undo(), true);
  }

  redo(): void {
    this.replay(this.history.redo(), false);
  }

  private replay(e: Entry | undefined, undo: boolean): void {
    if (!e) return;
    if (e.kind === 'cells') {
      if (e.changes.length)
        this.model.setMany(
          e.changes.map((c) => ({ addr: c.addr, input: undo ? c.before : c.after })),
        );
      for (const f of e.formats) this.model.setCellFormat(f.addr, undo ? f.before : f.after);
      const first = e.changes[0] ?? e.formats[0];
      if (first) this.sel.value = single(first.addr);
    } else this.restore(undo ? e.before : e.after);
    this.bump();
  }

  // ---- editing
  startEdit(initial?: string, fromBar = false): void {
    if (this.readOnly) return;
    const draft =
      initial ?? this.engine.toLocalInput(this.model.get(this.sel.value.anchor).input, this.locale);
    this.edit.value = { draft, fromBar };
  }

  setDraft(draft: string): void {
    const e = this.edit.value;
    if (e) this.edit.value = { ...e, draft };
  }

  commitEdit(move: Move = 'none', refocus = true): void {
    const e = this.edit.value;
    if (!e) return;
    this.edit.value = null;
    const { input, format } = this.engine.fromLocalInput(e.draft, this.locale);
    const addr = this.sel.value.anchor;
    this.apply([{ addr, input }], this.detected(addr, format));
    if (move !== 'none') this.sel.value = reduceKey(this.sel.value, MOVE_KEY[move], this.bounds());
    if (refocus) this.focusGrid();
  }

  /** A format detected in typed/pasted text applies to that cell only, unless it already shows it. */
  private detected(addr: CellAddr, format: ColumnFormat | undefined): FormatSet[] {
    if (!format) return [];
    const effective =
      this.model.cellFormat(addr)?.format ??
      this.model.meta().columns[colLetters(addr.col)]?.format;
    return effective === format ? [] : [{ addr, format: { format } }];
  }

  cancelEdit(): void {
    this.edit.value = null;
    this.focusGrid();
  }

  clearSelection(): void {
    const { r0, r1, c0, c1 } = rectOf(this.sel.value);
    const cells: Array<{ addr: CellAddr; input: string }> = [];
    for (let r = r0; r <= r1; r++)
      for (let c = c0; c <= c1; c++) cells.push({ addr: { row: r, col: c }, input: '' });
    this.apply(cells);
  }

  // ---- keyboard
  /** Grid-level key handling (not while editing). Returns true when the key was consumed. */
  onKey(k: KeyEvent): boolean {
    const key = k.key;
    const lower = key.toLowerCase();
    if (k.mod && !k.alt) {
      if (lower === 'z') return this.run(k.shift ? () => this.redo() : () => this.undo());
      if (lower === 'y') return this.run(() => this.redo());
      if (lower === 'd') return this.run(() => this.fill('down'));
      if (lower === 'r') return this.run(() => this.fill('right'));
    }
    if (key === 'F2' || (key === 'Enter' && !k.shift && !k.mod))
      return this.run(() => this.startEdit());
    if (key === 'Delete' || key === 'Backspace') return this.run(() => this.clearSelection());
    if (key.length === 1 && !k.mod && !k.alt) return this.run(() => this.startEdit(key));
    const next = reduceKey(this.sel.value, k, this.bounds());
    if (next === this.sel.value) return false;
    this.sel.value = next;
    return true;
  }

  private run(fn: () => void): true {
    fn();
    return true;
  }

  // ---- clipboard
  copyText(): string {
    const sel = this.sel.value;
    const tsv = selectionToTsv(this.model, sel);
    const { r0, c0 } = rectOf(sel);
    this.clip = {
      tsv,
      origin: { row: r0, col: c0 },
      inputs: selectionInputs(this.model, sel),
      formats: this.cellFormats(sel),
    };
    return tsv;
  }

  private cellFormats(sel: Selection): (CellFormat | undefined)[][] {
    const { r0, r1, c0, c1 } = rectOf(sel);
    const out: (CellFormat | undefined)[][] = [];
    for (let r = r0; r <= r1; r++) {
      const row: (CellFormat | undefined)[] = [];
      for (let c = c0; c <= c1; c++) row.push(this.model.cellFormat({ row: r, col: c }));
      out.push(row);
    }
    return out;
  }

  cutText(): string {
    const t = this.copyText();
    this.clearSelection();
    return t;
  }

  paste(text: string): void {
    if (this.readOnly) return;
    const sel = this.sel.value;
    const { r0, r1, c0, c1 } = rectOf(sel);
    let block: string[][];
    const internal = this.clip && this.clip.tsv === text ? this.clip : null;
    // Per source cell, same shape as `block`: internal paste carries the copied cell formats,
    // external paste the formats detected in the text.
    let srcFormats: (CellFormat | undefined)[][];
    if (internal) {
      const dRow = r0 - internal.origin.row;
      const dCol = c0 - internal.origin.col;
      block = internal.inputs.map((row) =>
        row.map((s) => (s.startsWith('=') ? this.engine.shiftFormula(s, dRow, dCol) : s)),
      );
      srcFormats = internal.formats;
    } else {
      srcFormats = [];
      block = parseTsv(text).map((row) => {
        const fr: (CellFormat | undefined)[] = [];
        srcFormats.push(fr);
        return row.map((cell) => {
          const { input, format } = this.engine.fromLocalInput(cell, this.locale);
          fr.push(format ? { format } : undefined);
          return input;
        });
      });
    }
    if (!block.length) return;
    const h = block.length;
    const w = Math.max(...block.map((r) => r.length));
    // A single value fills the whole selection, like Sheets.
    const tileR = h === 1 && w === 1 ? r1 - r0 + 1 : h;
    const tileC = h === 1 && w === 1 ? c1 - c0 + 1 : w;
    const cells: Array<{ addr: CellAddr; input: string }> = [];
    const formats: FormatSet[] = [];
    for (let r = 0; r < tileR; r++)
      for (let c = 0; c < tileC; c++) {
        const sr = h === 1 && w === 1 ? 0 : r;
        const sc = h === 1 && w === 1 ? 0 : c;
        const addr = { row: r0 + r, col: c0 + c };
        cells.push({ addr, input: block[sr]?.[sc] ?? '' });
        const f = srcFormats[sr]?.[sc];
        if (internal) formats.push({ addr, format: f });
        else if (f) formats.push(...this.detected(addr, f.format));
      }
    this.apply(cells, formats);
    this.sel.value = {
      anchor: { row: r0, col: c0 },
      focus: { row: r0 + tileR - 1, col: c0 + tileC - 1 },
    };
  }

  fill(dir: 'down' | 'right'): void {
    const { r0, r1, c0, c1 } = rectOf(this.sel.value);
    const cells: Array<{ addr: CellAddr; input: string }> = [];
    const formats: FormatSet[] = [];
    const down = dir === 'down';
    // One row/column selected: fill from the neighbour above/left, like Sheets.
    const single1 = down ? r0 === r1 : c0 === c1;
    const srcStart = single1 ? (down ? r0 - 1 : c0 - 1) : down ? r0 : c0;
    if (srcStart < 0) return;
    const from = srcStart + 1;
    if (down) {
      for (let c = c0; c <= c1; c++) {
        const srcAddr = { row: srcStart, col: c };
        const src = this.model.get(srcAddr).input;
        const fmt = this.model.cellFormat(srcAddr);
        for (let r = from; r <= r1; r++) {
          const addr = { row: r, col: c };
          cells.push({ addr, input: this.shift(src, r - srcStart, 0) });
          formats.push({ addr, format: fmt });
        }
      }
    } else {
      for (let r = r0; r <= r1; r++) {
        const srcAddr = { row: r, col: srcStart };
        const src = this.model.get(srcAddr).input;
        const fmt = this.model.cellFormat(srcAddr);
        for (let c = from; c <= c1; c++) {
          const addr = { row: r, col: c };
          cells.push({ addr, input: this.shift(src, 0, c - srcStart) });
          formats.push({ addr, format: fmt });
        }
      }
    }
    this.apply(cells, formats);
  }

  private shift(input: string, dRow: number, dCol: number): string {
    return input.startsWith('=') ? this.engine.shiftFormula(input, dRow, dCol) : input;
  }

  // ---- structure & format
  insertRows(at: number, count: number): void {
    this.structural(() => this.model.insertRows(at, count));
  }
  deleteRows(at: number, count: number): void {
    this.structural(() => this.model.deleteRows(at, count));
  }
  insertCols(at: number, count: number): void {
    this.structural(() => this.model.insertCols(at, count));
  }
  deleteCols(at: number, count: number): void {
    this.structural(() => this.model.deleteCols(at, count));
  }

  /** Context-menu entry point operating on the current selection. */
  structure(op: 'insert-before' | 'insert-after' | 'delete', axis: Axis): void {
    const { r0, r1, c0, c1 } = rectOf(this.sel.value);
    const [lo, hi] = axis === 'row' ? [r0, r1] : [c0, c1];
    const count = hi - lo + 1;
    const at = op === 'insert-after' ? hi + 1 : lo;
    if (axis === 'row') {
      if (op === 'delete') this.deleteRows(at, count);
      else this.insertRows(at, count);
    } else if (op === 'delete') this.deleteCols(at, count);
    else this.insertCols(at, count);
  }

  setFormat(format: ColumnFormat | undefined): void {
    const { c0, c1 } = rectOf(this.sel.value);
    this.structural(() => {
      for (let c = c0; c <= c1; c++) {
        const { format: _old, ...rest } = this.model.meta().columns[colLetters(c)] ?? {};
        const next = format ? { ...rest, format } : rest;
        this.model.setColumnMeta(c, Object.keys(next).length ? next : undefined);
      }
    });
  }

  setColumnWidth(col: number, width: number): void {
    const w = Math.max(MIN_COL_W, Math.round(width));
    this.model.setColumnMeta(col, { ...this.model.meta().columns[colLetters(col)], width: w });
    this.bump();
  }

  // ---- selection (mouse)
  selectRow(row: number, extend = false): void {
    const cols = this.bounds().cols;
    const a = extend ? this.sel.value.anchor.row : row;
    this.sel.value = { anchor: { row: a, col: 0 }, focus: { row, col: cols - 1 } };
  }

  selectCol(col: number, extend = false): void {
    const rows = this.bounds().rows;
    const a = extend ? this.sel.value.anchor.col : col;
    this.sel.value = { anchor: { row: 0, col: a }, focus: { row: rows - 1, col } };
  }
}
