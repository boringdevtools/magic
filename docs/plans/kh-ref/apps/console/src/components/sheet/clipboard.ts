import type { SheetModel } from './contract';
import { rectOf, type Selection } from './selection';

/** Canonical inputs of the selection, row-major. */
export function selectionInputs(model: SheetModel, sel: Selection): string[][] {
  const { r0, r1, c0, c1 } = rectOf(sel);
  const out: string[][] = [];
  for (let r = r0; r <= r1; r++) {
    const row: string[] = [];
    for (let c = c0; c <= c1; c++) row.push(model.get({ row: r, col: c }).input);
    out.push(row);
  }
  return out;
}

const tsvCell = (s: string): string => (/[\t\n\r"]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s);

export function toTsv(rows: string[][]): string {
  return rows.map((r) => r.map(tsvCell).join('\t')).join('\n');
}

/** Display text (what the user sees), which is what Sheets/Excel expect on the clipboard. */
export function selectionToTsv(model: SheetModel, sel: Selection): string {
  const { r0, r1, c0, c1 } = rectOf(sel);
  const rows: string[][] = [];
  for (let r = r0; r <= r1; r++) {
    const row: string[] = [];
    for (let c = c0; c <= c1; c++) {
      const cell = model.get({ row: r, col: c });
      // Literal text that looks like a formula is stored as `'=x`; keep the apostrophe so an
      // external paste (or paste back) stays text instead of becoming a formula.
      row.push(cell.input.startsWith("'=") ? cell.input : cell.display);
    }
    rows.push(row);
  }
  return toTsv(rows);
}

export function parseTsv(text: string): string[][] {
  if (text === '') return [];
  const rows: string[][] = [];
  let row: string[] = [];
  let cell = '';
  let q = false;
  let cellStart = true;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i] as string;
    if (q) {
      if (ch === '"' && text[i + 1] === '"') {
        cell += '"';
        i++;
      } else if (ch === '"') q = false;
      else cell += ch;
    } else if (ch === '"' && cellStart) {
      q = true;
      cellStart = false;
    } else if (ch === '\t') {
      row.push(cell);
      cell = '';
      cellStart = true;
    } else if (ch === '\n' || ch === '\r') {
      if (ch === '\r' && text[i + 1] === '\n') i++;
      row.push(cell);
      rows.push(row);
      row = [];
      cell = '';
      cellStart = true;
    } else {
      cell += ch;
      cellStart = false;
    }
  }
  // Excel/Sheets end with a newline: that is a terminator, not an extra empty row.
  if (cell !== '' || row.length) {
    row.push(cell);
    rows.push(row);
  }
  return rows;
}
