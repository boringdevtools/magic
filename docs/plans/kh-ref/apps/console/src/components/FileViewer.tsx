import { Logger } from '@kaihuman/core';
import { lazy, Suspense } from 'preact/compat';
import { useEffect, useState } from 'preact/hooks';

const logger = new Logger('FileViewer');

// Separate chunk: the engine and grid only load when a sheet is opened.
const SheetFileView = lazy(() => import('./SheetFileView'));
const isSheetPath = (p: string) => /\.sheet\.csv(\.enc)?$/i.test(p);

import { githubFileStore } from '@kaihuman/core';
import { EncryptedTileWrapper, type TileDef } from '@kaihuman/ui';
import { frozenMessage, isFrozenPath } from '../lib/business/guards';
import { CodeMirrorEditor } from './editor/CodeMirrorEditor';

interface FileViewerProps {
  path: string;
  zenMode?: boolean;
  contentOverride?: string;
  onSaveOverride?: (newContent: string) => void;
}

const FrozenBanner = ({ path }: { path: string }) => (
  <div
    role="note"
    className="flex flex-wrap items-center gap-x-3 px-3 py-1.5 text-xs font-mono border-b border-[var(--los-warning)] text-[var(--los-warning)] bg-[var(--los-bg)]"
  >
    <span>{frozenMessage(path)}</span>
    <a href="/business" className="underline">
      Open Business
    </a>
  </div>
);

export const FileViewer = (props: FileViewerProps) => {
  const [showSource, setShowSource] = useState(false);
  if (!isSheetPath(props.path)) return <FileViewerBody {...props} />;
  return (
    <div className="h-full w-full flex flex-col">
      <div className="flex justify-end px-2 py-1 border-b border-[var(--los-border)]">
        <button
          type="button"
          onClick={() => setShowSource((v) => !v)}
          className="px-2 py-0.5 text-[10px] font-mono text-[var(--los-muted)] hover:text-[var(--los-fg)]"
        >
          {showSource ? 'View sheet' : 'View source'}
        </button>
      </div>
      <div className="flex-1 min-h-0 relative">
        <FileViewerBody {...props} source={showSource} />
      </div>
    </div>
  );
};

const FileViewerBody = ({
  path,
  zenMode,
  contentOverride,
  onSaveOverride,
  source = false,
}: FileViewerProps & { source?: boolean }) => {
  const frozen = isFrozenPath(path);
  const sheet = isSheetPath(path) && !source;
  const renderSheet = (content: string | undefined, save: ((c: string) => void) | undefined) => (
    <Suspense fallback={null}>
      <SheetFileView
        key={path}
        path={path}
        contentOverride={content}
        onSaveOverride={save}
        encrypted={/\.enc$/i.test(path)}
        readOnly={frozen}
      />
    </Suspense>
  );

  // When this component mounts (tile focused), load the file ONLY if no content override is provided
  useEffect(() => {
    if (contentOverride !== undefined) return;

    logger.debug(`Mounting for ${path}`);
    if (!path) logger.error('Path is empty!');
    githubFileStore.openFile(path);
  }, [path, contentOverride]);

  // If MainApp already decrypted the file, it passes the plaintext via contentOverride.
  // We can skip the redundant encryption wrapper entirely.
  if (contentOverride !== undefined) {
    return (
      <div className="h-full w-full flex flex-col">
        {frozen && <FrozenBanner path={path} />}
        <div className="flex-1 min-h-0 relative">
          {sheet ? (
            renderSheet(contentOverride, onSaveOverride)
          ) : (
            <CodeMirrorEditor
              readOnly={frozen}
              path={path}
              zenMode={zenMode}
              initialContent={contentOverride}
              onChange={() => {}} // Editor internal state handles tracking dirty
              onSave={(newContent) => onSaveOverride?.(newContent)}
            />
          )}
        </div>
      </div>
    );
  }

  const isEncrypted = /\.enc$/i.test(path ?? '');

  // CodeMirrorEditor connects to the store internally to get content
  // for githubFileStore.activeFile
  return (
    <div className="h-full w-full flex flex-col">
      {frozen && <FrozenBanner path={path} />}
      <div className="flex-1 min-h-0 relative">
        {isEncrypted ? (
          <EncryptedTileWrapper
            tile={
              {
                id: path,
                rawContent: githubFileStore.openFiles.value[path]?.content,
                onContentChange: (newContent: string) => {
                  githubFileStore.updateFileContent(path, newContent);
                  githubFileStore
                    .saveFile(path)
                    .catch((e) => logger.error('Failed to save encrypted file', e));
                },
              } as TileDef
            }
            mode={zenMode ? 'FOCUS' : 'FOCUS'}
          >
            {(decryptedContent: string, handleSave: (newContent: string) => void) =>
              sheet ? (
                renderSheet(decryptedContent, handleSave)
              ) : (
                <CodeMirrorEditor
                  readOnly={frozen}
                  path={path}
                  zenMode={zenMode}
                  initialContent={decryptedContent}
                  onChange={() => {}} // Editor internal state handles tracking dirty
                  onSave={(newContent) => handleSave(newContent)}
                />
              )
            }
          </EncryptedTileWrapper>
        ) : sheet ? (
          renderSheet(undefined, undefined)
        ) : (
          <CodeMirrorEditor path={path} zenMode={zenMode} readOnly={frozen} />
        )}
      </div>
    </div>
  );
};
