import type { SheetEngine } from './contract';
import type { SheetController } from './controller';
import { rectOf } from './selection';
import { colLetters } from './viewport';

export interface Stats {
  sum: number;
  count: number;
  average: number;
}

/** Numeric aggregates over the selection, clamped to the used range so select-all stays cheap. */
export function selectionStats(ctl: SheetController): Stats {
  const { r0, r1, c0, c1 } = rectOf(ctl.sel.value);
  const used = ctl.model.size();
  let sum = 0;
  let count = 0;
  for (let r = r0; r <= Math.min(r1, used.rows - 1); r++)
    for (let c = c0; c <= Math.min(c1, used.cols - 1); c++) {
      const v = ctl.model.get({ row: r, col: c }).value;
      if (v.kind === 'number') {
        sum += v.value;
        count++;
      }
    }
  return { sum, count, average: count ? sum / count : 0 };
}

export function StatusBar({
  ctl,
  engine,
  locale,
}: {
  ctl: SheetController;
  engine: SheetEngine;
  locale: string;
}) {
  ctl.rev.value;
  const sel = ctl.sel.value;
  const { r0, r1, c0, c1 } = rectOf(sel);
  const multi = r0 !== r1 || c0 !== c1;
  let body: string;
  if (multi) {
    const s = selectionStats(ctl);
    const meta = ctl.model.meta().columns[colLetters(c0)];
    const f = (n: number) => engine.formatValue({ kind: 'number', value: n }, meta, locale);
    body = `Sum ${f(s.sum)} · Average ${f(s.average)} · Count ${s.count}`;
  } else body = `${colLetters(sel.anchor.col)}${sel.anchor.row + 1}`;
  return (
    <div
      class="border-t px-2 text-xs"
      style={{
        borderColor: 'var(--los-border)',
        color: 'var(--los-muted)',
        height: 24,
        lineHeight: '24px',
        fontFamily: 'var(--los-font-mono)',
      }}
      data-testid="sheet-status"
    >
      {body}
    </div>
  );
}
