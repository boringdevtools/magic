import type { SheetController } from './controller';
import { colLetters } from './viewport';

export function FormulaBar({
  ctl,
  locale,
  engine,
}: {
  ctl: SheetController;
  locale: string;
  engine: { toLocalInput(i: string, l: string): string };
}) {
  ctl.rev.value;
  const a = ctl.sel.value.anchor;
  const edit = ctl.edit.value;
  const value = edit ? edit.draft : engine.toLocalInput(ctl.model.get(a).input, locale);
  return (
    <div
      class="flex items-center gap-2 border-b px-2"
      style={{ borderColor: 'var(--los-border)', height: 28, fontFamily: 'var(--los-font-mono)' }}
    >
      <span
        class="w-14 shrink-0 text-xs"
        style={{ color: 'var(--los-muted)' }}
        data-testid="sheet-addr"
      >
        {colLetters(a.col)}
        {a.row + 1}
      </span>
      <input
        class="min-w-0 flex-1 bg-transparent text-sm outline-none"
        style={{ color: 'var(--los-fg)' }}
        aria-label="Formula bar"
        value={value}
        readOnly={ctl.readOnly}
        onFocus={() => {
          if (!ctl.edit.value) ctl.startEdit(undefined, true);
        }}
        onInput={(e) => {
          if (!ctl.edit.value) ctl.startEdit('', true);
          ctl.setDraft((e.currentTarget as HTMLInputElement).value);
        }}
        onBlur={() => {
          if (ctl.edit.value?.fromBar) ctl.commitEdit('none', false);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            ctl.commitEdit('down');
          } else if (e.key === 'Escape') {
            e.preventDefault();
            ctl.cancelEdit();
          }
        }}
      />
    </div>
  );
}
