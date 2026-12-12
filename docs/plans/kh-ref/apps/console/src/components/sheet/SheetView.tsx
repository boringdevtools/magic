import { useEffect, useRef, useState } from 'preact/hooks';
import { ContextMenu, type MenuState } from './ContextMenu';
import type { SheetEngine } from './contract';
import { SheetController } from './controller';
import { FormulaBar } from './FormulaBar';
import { Grid } from './Grid';
import { StatusBar } from './StatusBar';

export interface SheetViewProps {
  /** Plaintext CSV (decrypted by the caller for `.enc` files). */
  content: string;
  /** Sidecar JSON or null. */
  meta?: string | null;
  locale?: string;
  readOnly?: boolean;
  onSave: (csv: string, metaJson: string | null) => void;
  engine: SheetEngine;
  /** Filled with a probe for unsaved edits, so the owner can tell when remounting would lose them. */
  dirtyRef?: { current: (() => boolean) | null };
}

/** Mount once per file: `content`/`meta` are read at mount; remount (key) to load another file. */
export function SheetView(props: SheetViewProps) {
  const locale = props.locale ?? 'en-US';
  const ref = useRef<SheetController | null>(null);
  if (!ref.current)
    ref.current = new SheetController(
      props.engine,
      locale,
      props.content,
      props.meta ?? null,
      props.onSave,
      props.readOnly ?? false,
    );
  const ctl = ref.current;
  ctl.onSave = props.onSave;
  if (props.dirtyRef) props.dirtyRef.current = () => ctl.isDirty;
  const [menu, setMenu] = useState<MenuState | null>(null);

  useEffect(() => () => ctl.flush(), [ctl]);

  return (
    <div
      class="flex h-full min-h-0 flex-col"
      onFocusOut={(e) => {
        const next = e.relatedTarget as Node | null;
        if (!next || !(e.currentTarget as HTMLElement).contains(next)) ctl.flush();
      }}
    >
      <FormulaBar ctl={ctl} locale={locale} engine={props.engine} />
      <Grid ctl={ctl} onContextMenu={(x, y) => setMenu({ x, y })} />
      <StatusBar ctl={ctl} engine={props.engine} locale={locale} />
      {menu && <ContextMenu ctl={ctl} state={menu} onClose={() => setMenu(null)} />}
    </div>
  );
}
