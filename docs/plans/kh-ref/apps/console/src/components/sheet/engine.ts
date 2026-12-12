import {
  createSheet,
  formatValue,
  fromLocalInput,
  parseSheetMeta,
  shiftFormula,
  toLocalInput,
} from '@kaihuman/formats/sheet';
import type { SheetEngine } from './contract';

export const sheetEngine: SheetEngine = {
  createSheet,
  parseSheetMeta,
  fromLocalInput,
  toLocalInput,
  shiftFormula,
  formatValue,
};
