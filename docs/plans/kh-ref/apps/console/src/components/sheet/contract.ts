// Types come from the engine contract; the engine itself is injected via `SheetEngine`
// so this UI builds and tests without the real implementation.
import type {
  CellValue,
  ColumnFormat,
  ColumnMeta,
  CreateSheetOptions,
  SheetMeta,
  SheetModel,
} from '@kaihuman/formats/sheet';

export type {
  CellAddr,
  CellFormat,
  CellValue,
  CellView,
  ColumnFormat,
  ColumnMeta,
  CreateSheetOptions,
  SheetMeta,
  SheetModel,
} from '@kaihuman/formats/sheet';

/** Everything the UI needs from the engine beyond `SheetModel`. Integration supplies the real one. */
export interface SheetEngine {
  createSheet(csv: string, opts?: CreateSheetOptions): SheetModel;
  parseSheetMeta(json: string | null): SheetMeta;
  fromLocalInput(text: string, locale: string): { input: string; format?: ColumnFormat };
  toLocalInput(input: string, locale: string): string;
  shiftFormula(input: string, dRow: number, dCol: number): string;
  formatValue(v: CellValue, meta: ColumnMeta | undefined, locale: string): string;
}
