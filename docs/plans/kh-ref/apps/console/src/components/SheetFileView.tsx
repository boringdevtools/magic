import { githubFileStore, Logger } from '@kaihuman/core';
import { parseSheetMeta, serializeSheetMeta } from '@kaihuman/formats/sheet';
import { useEffect, useRef, useState } from 'preact/hooks';
import { sheetEngine } from './sheet/engine';
import { SheetView } from './sheet/SheetView';

const logger = new Logger('SheetFileView');

/** `x.sheet.csv` -> `x.sheet.json`. */
export const sidecarPath = (csvPath: string) => csvPath.replace(/\.csv$/i, '.json');

interface Props {
  path: string;
  /** Decrypted or tile-supplied CSV. Without it the CSV is read from the file store. */
  contentOverride?: string;
  /** Saves the CSV through the caller (required for encrypted files). */
  onSaveOverride?: (csv: string) => void;
  /** Encrypted files never get a sidecar: its JSON would be plaintext in the repository. */
  encrypted: boolean;
  readOnly: boolean;
}

async function loadSidecar(path: string): Promise<string | null> {
  const side = sidecarPath(path);
  // Opening a path that is not in the tree would raise a store-wide error.
  if (!githubFileStore.tree.peek().some((t) => t.path === side)) return null;
  try {
    await githubFileStore.openFile(side);
  } catch (e) {
    logger.error('Failed to load sheet sidecar', e);
  }
  return githubFileStore.openFiles.peek()[side]?.content ?? null;
}

/** Reads as defaults; written over a sidecar whose formats/widths were all removed. */
const EMPTY_SIDECAR = '{\n  "version": 1,\n  "columns": {}\n}\n';

const sidecarExists = (path: string) =>
  !!githubFileStore.openFiles.peek()[path] ||
  githubFileStore.tree.peek().some((t) => t.path === path);

async function saveSidecar(path: string, json: string) {
  const side = sidecarPath(path);
  const store = githubFileStore;
  if (store.openFiles.peek()[side]) {
    store.updateFileContent(side, json);
    await store.saveFile(side);
  } else if (store.tree.peek().some((t) => t.path === side)) {
    await store.openFile(side);
    store.updateFileContent(side, json);
    await store.saveFile(side);
  } else {
    await store.createFile(side, json); // saves too
  }
}

export default function SheetFileView({
  path,
  contentOverride,
  onSaveOverride,
  encrypted,
  readOnly,
}: Props) {
  const [meta, setMeta] = useState<string | null | undefined>(encrypted ? null : undefined);
  // The CSV the mounted sheet last loaded or saved, to tell our own save echo from a real change.
  const known = useRef<string | undefined>(undefined);
  const version = useRef(0);
  const dirty = useRef<(() => boolean) | null>(null);

  // Read the CSV from the store only when nobody supplied it.
  useEffect(() => {
    if (contentOverride !== undefined || encrypted) return;
    void githubFileStore.openFile(path);
  }, [path, contentOverride, encrypted]);

  useEffect(() => {
    if (encrypted) return;
    let live = true;
    loadSidecar(path).then((m) => live && setMeta(m));
    return () => {
      live = false;
    };
  }, [path, encrypted]);

  const csv = contentOverride ?? githubFileStore.openFiles.value[path]?.content;
  if (csv === undefined || meta === undefined) {
    return <div className="p-4 text-xs font-mono text-[var(--los-muted)]">Loading…</div>;
  }

  // SheetView reads its content only at mount, so newer content (a store revalidation, a new
  // override) needs a remount. Known limitation: while the user has unsaved edits the sheet is
  // kept, and its next save overwrites the newer content; discarding edits would be worse.
  if (known.current === undefined) known.current = csv;
  else if (csv !== known.current && !dirty.current?.()) {
    known.current = csv;
    version.current++;
  }

  // CSV first, then the sidecar; a failed sidecar must not lose the CSV.
  const save = async (newCsv: string, metaJson: string | null) => {
    known.current = newCsv;
    try {
      if (onSaveOverride) onSaveOverride(newCsv);
      else if (!encrypted) {
        githubFileStore.updateFileContent(path, newCsv);
        await githubFileStore.saveFile(path);
      }
    } catch (e) {
      logger.error('Failed to save sheet', e);
    }
    if (encrypted) return;
    // Default meta never creates a sidecar, but an existing one must be reset or it would bring
    // the removed formats back on the next load.
    let json = metaJson;
    if (json === null) {
      const side = sidecarPath(path);
      const cur = githubFileStore.openFiles.peek()[side]?.content ?? null;
      const stale =
        cur === null ? sidecarExists(side) : serializeSheetMeta(parseSheetMeta(cur)) !== null;
      if (!stale) return;
      json = EMPTY_SIDECAR;
    }
    try {
      await saveSidecar(path, json);
    } catch (e) {
      logger.error('Failed to save sheet sidecar', e);
    }
  };

  return (
    <SheetView
      key={`${path}:${version.current}`}
      dirtyRef={dirty}
      content={csv}
      meta={meta}
      locale={navigator.language}
      readOnly={readOnly}
      onSave={(c, m) => void save(c, m)}
      engine={sheetEngine}
    />
  );
}
