import type { JSX } from 'preact';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import type { SheetController } from './controller';
import { rectOf } from './selection';
import {
  autoScrollDelta,
  colLetters,
  colOffsets,
  findCol,
  HEADER_H,
  type Range,
  ROW_H,
  ROW_HEADER_W,
  sameRange,
  visibleRange,
} from './viewport';

const FALLBACK_VIEWPORT = { w: 800, h: 600 };

interface GridProps {
  ctl: SheetController;
  onContextMenu: (x: number, y: number) => void;
}

export function Grid({ ctl, onContextMenu }: GridProps) {
  ctl.rev.value;
  const sel = ctl.sel.value;
  const edit = ctl.edit.value;
  const scroller = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const scrollPos = useRef({ top: 0, left: 0 });
  const lastRange = useRef<Range | null>(null);
  const dragging = useRef(false);
  const lastPointer = useRef({ x: 0, y: 0 });
  const dragTimer = useRef<ReturnType<typeof setInterval> | null>(null);
  /** Refreshed every render so the interval always sees current layout. */
  const dragTick = useRef<() => void>(() => {});
  const [viewport, setViewport] = useState(FALLBACK_VIEWPORT);
  const [, force] = useState(0);

  const bounds = ctl.bounds();
  const widths = ctl.colWidths();
  const offs = colOffsets(widths);
  const freeze = Math.min(ctl.model.meta().freeze?.rows ?? 0, bounds.rows);
  const range = visibleRange(
    scrollPos.current.top,
    scrollPos.current.left,
    viewport.h,
    viewport.w,
    ROW_H,
    widths,
  );
  lastRange.current = range;
  const r1 = Math.min(range.r1, bounds.rows);
  const totalW = ROW_HEADER_W + (offs[offs.length - 1] as number);
  const totalH = HEADER_H + bounds.rows * ROW_H;
  const { r0: sr0, r1: sr1, c0: sc0, c1: sc1 } = rectOf(sel);

  ctl.focusGrid = () => scroller.current?.focus();

  useEffect(() => {
    const el = scroller.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => {
      if (el.clientWidth) setViewport({ w: el.clientWidth, h: el.clientHeight });
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Keep the focused cell on screen after keyboard navigation.
  const f = sel.focus;
  const o = offs;
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el || !el.clientWidth) return;
    const top = f.row * ROW_H;
    const frozenH = freeze * ROW_H;
    if (f.row >= freeze) {
      if (top < el.scrollTop + frozenH) el.scrollTop = top - frozenH;
      else if (top + ROW_H > el.scrollTop + el.clientHeight - HEADER_H)
        el.scrollTop = top + ROW_H - el.clientHeight + HEADER_H;
    }
    const left = o[f.col] as number;
    const right = o[f.col + 1] as number;
    if (left < el.scrollLeft) el.scrollLeft = left;
    else if (right > el.scrollLeft + el.clientWidth - ROW_HEADER_W)
      el.scrollLeft = right - el.clientWidth + ROW_HEADER_W;
  }, [f.row, f.col, freeze, o]);

  const editing = !!edit && !edit.fromBar;
  useLayoutEffect(() => {
    const el = input.current;
    if (editing && el) {
      el.focus();
      el.setSelectionRange(el.value.length, el.value.length);
    }
  }, [editing]);

  const onScroll = (e: JSX.TargetedEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    scrollPos.current = { top: el.scrollTop, left: el.scrollLeft };
    const next = visibleRange(el.scrollTop, el.scrollLeft, viewport.h, viewport.w, ROW_H, widths);
    if (!sameRange(lastRange.current, next)) force((n) => n + 1);
  };

  const hit = (e: { clientX: number; clientY: number }) => {
    const el = scroller.current as HTMLDivElement;
    const rect = el.getBoundingClientRect();
    const vx = e.clientX - rect.left;
    const vy = e.clientY - rect.top;
    const frozenBottom = HEADER_H + freeze * ROW_H;
    const y = vy < frozenBottom ? vy - HEADER_H : vy + el.scrollTop - HEADER_H;
    const x = vx + el.scrollLeft - ROW_HEADER_W;
    return {
      onColHeader: vy < HEADER_H,
      onRowHeader: vx < ROW_HEADER_W,
      row: Math.min(Math.max(0, Math.floor(y / ROW_H)), bounds.rows - 1),
      col: x < 0 ? 0 : Math.min(findCol(offs, x), widths.length - 1),
    };
  };

  dragTick.current = () => {
    const el = scroller.current;
    if (!el || !dragging.current) return;
    const rect = el.getBoundingClientRect();
    const dx = autoScrollDelta(lastPointer.current.x, rect.left + ROW_HEADER_W, rect.right);
    const dy = autoScrollDelta(
      lastPointer.current.y,
      rect.top + HEADER_H + freeze * ROW_H,
      rect.bottom,
    );
    if (!dx && !dy) return;
    el.scrollLeft += dx;
    el.scrollTop += dy;
    extendDrag({ clientX: lastPointer.current.x, clientY: lastPointer.current.y });
  };

  const stopDrag = () => {
    dragging.current = false;
    if (dragTimer.current) clearInterval(dragTimer.current);
    dragTimer.current = null;
    window.removeEventListener('pointerup', stopDrag);
  };
  useEffect(() => stopDrag, []);

  const startDrag = (e: { clientX: number; clientY: number }) => {
    dragging.current = true;
    lastPointer.current = { x: e.clientX, y: e.clientY };
    if (!dragTimer.current) dragTimer.current = setInterval(() => dragTick.current(), 50);
    // The pointer may be released outside the grid.
    window.addEventListener('pointerup', stopDrag);
  };

  const onPointerDown = (e: JSX.TargetedPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest('[data-resize],input')) return;
    const h = hit(e);
    if (ctl.edit.value) ctl.commitEdit('none', false);
    scroller.current?.focus();
    if (h.onColHeader && h.onRowHeader) {
      ctl.sel.value = {
        anchor: { row: 0, col: 0 },
        focus: { row: bounds.rows - 1, col: bounds.cols - 1 },
      };
    } else if (h.onColHeader) ctl.selectCol(h.col, e.shiftKey);
    else if (h.onRowHeader) ctl.selectRow(h.row, e.shiftKey);
    else {
      const focus = { row: h.row, col: h.col };
      ctl.sel.value = e.shiftKey
        ? { anchor: ctl.sel.value.anchor, focus }
        : { anchor: focus, focus };
      startDrag(e);
      scroller.current?.setPointerCapture?.(e.pointerId);
    }
  };

  const extendDrag = (e: { clientX: number; clientY: number }) => {
    const h = hit(e);
    const cur = ctl.sel.value;
    if (cur.focus.row !== h.row || cur.focus.col !== h.col)
      ctl.sel.value = { anchor: cur.anchor, focus: { row: h.row, col: h.col } };
  };

  const onPointerMove = (e: JSX.TargetedPointerEvent<HTMLDivElement>) => {
    if (!dragging.current) return;
    lastPointer.current = { x: e.clientX, y: e.clientY };
    extendDrag(e);
  };

  const onKeyDown = (e: JSX.TargetedKeyboardEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget) return;
    const handled = ctl.onKey({
      key: e.key,
      shift: e.shiftKey,
      mod: e.ctrlKey || e.metaKey,
      alt: e.altKey,
    });
    if (handled) e.preventDefault();
  };

  const clip = (cut: boolean) => (e: JSX.TargetedClipboardEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget || !e.clipboardData) return;
    e.clipboardData.setData('text/plain', cut ? ctl.cutText() : ctl.copyText());
    e.preventDefault();
  };

  const onPaste = (e: JSX.TargetedClipboardEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget || !e.clipboardData) return;
    ctl.paste(e.clipboardData.getData('text/plain'));
    e.preventDefault();
  };

  const startResize = (col: number) => (e: JSX.TargetedPointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    const startX = e.clientX;
    const startW = widths[col] as number;
    const move = (ev: PointerEvent) => ctl.setColumnWidth(col, startW + ev.clientX - startX);
    const up = () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };

  const cell = (r: number, c: number) => {
    const v = ctl.model.get({ row: r, col: c });
    if (v.display === '') return null;
    const isNum = v.value.kind === 'number';
    const isErr = v.value.kind === 'error';
    return (
      <div
        key={`${r}:${c}`}
        data-cell={`${r}:${c}`}
        style={{
          position: 'absolute',
          left: offs[c],
          top: r * ROW_H,
          width: widths[c],
          height: ROW_H,
          lineHeight: `${ROW_H}px`,
          padding: '0 6px',
          boxSizing: 'border-box',
          overflow: 'hidden',
          whiteSpace: 'nowrap',
          textOverflow: 'ellipsis',
          textAlign: isNum ? 'right' : 'left',
          color: isErr ? '#f87171' : undefined,
          borderRight: '1px solid var(--los-border)',
          borderBottom: '1px solid var(--los-border)',
        }}
      >
        {v.display}
      </div>
    );
  };

  const bodyCells: JSX.Element[] = [];
  for (let r = Math.max(range.r0, freeze); r < r1; r++)
    for (let c = range.c0; c < range.c1; c++) {
      const n = cell(r, c);
      if (n) bodyCells.push(n);
    }
  const frozenCells: JSX.Element[] = [];
  for (let r = 0; r < freeze; r++)
    for (let c = range.c0; c < range.c1; c++) {
      const n = cell(r, c);
      if (n) frozenCells.push(n);
    }

  const hdrStyle = (selected: boolean): JSX.CSSProperties => ({
    position: 'absolute',
    boxSizing: 'border-box',
    textAlign: 'center',
    fontSize: 11,
    color: 'var(--los-muted)',
    background: selected ? 'var(--los-accent-dim)' : 'var(--los-bg)',
    borderRight: '1px solid var(--los-border)',
    borderBottom: '1px solid var(--los-border)',
  });

  const colHeaders: JSX.Element[] = [];
  for (let c = range.c0; c < range.c1; c++)
    colHeaders.push(
      <div
        key={c}
        style={{
          ...hdrStyle(c >= sc0 && c <= sc1),
          left: ROW_HEADER_W + (offs[c] as number),
          width: widths[c],
          height: HEADER_H,
          lineHeight: `${HEADER_H}px`,
        }}
      >
        {colLetters(c)}
        <div
          data-resize={c}
          onPointerDown={startResize(c)}
          style={{
            position: 'absolute',
            right: -3,
            top: 0,
            width: 6,
            height: '100%',
            cursor: 'col-resize',
            zIndex: 5,
          }}
        />
      </div>,
    );
  const rowHeader = (r: number) => (
    <div
      key={r}
      style={{
        ...hdrStyle(r >= sr0 && r <= sr1),
        top: r * ROW_H,
        left: 0,
        width: ROW_HEADER_W,
        height: ROW_H,
        lineHeight: `${ROW_H}px`,
      }}
    >
      {r + 1}
    </div>
  );
  const rowHeaders: JSX.Element[] = [];
  for (let r = Math.max(range.r0, freeze); r < r1; r++) rowHeaders.push(rowHeader(r));

  const selRect = {
    left: offs[sc0] as number,
    top: sr0 * ROW_H,
    width: (offs[sc1 + 1] as number) - (offs[sc0] as number),
    height: (sr1 - sr0 + 1) * ROW_H,
  };
  const a = sel.anchor;

  return (
    <div
      ref={scroller}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: the grid is one focusable widget that owns all keyboard input
      tabIndex={0}
      role="application"
      aria-label="Spreadsheet"
      data-testid="sheet-grid"
      class="outline-none"
      style={{
        position: 'relative',
        flex: 1,
        minHeight: 0,
        overflow: 'auto',
        background: 'var(--los-bg)',
        color: 'var(--los-fg)',
        fontSize: 13,
        fontFamily: 'var(--los-font-mono)',
        userSelect: 'none',
      }}
      onScroll={onScroll}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={stopDrag}
      onPointerCancel={stopDrag}
      onDblClick={(e) => {
        const h = hit(e);
        if (!h.onColHeader && !h.onRowHeader) ctl.startEdit();
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        const h = hit(e);
        const cur = rectOf(ctl.sel.value);
        if (
          !h.onColHeader &&
          !h.onRowHeader &&
          !(h.row >= cur.r0 && h.row <= cur.r1 && h.col >= cur.c0 && h.col <= cur.c1)
        )
          ctl.sel.value = { anchor: { row: h.row, col: h.col }, focus: { row: h.row, col: h.col } };
        else if (h.onColHeader && !(h.col >= cur.c0 && h.col <= cur.c1)) ctl.selectCol(h.col);
        else if (h.onRowHeader && !(h.row >= cur.r0 && h.row <= cur.r1)) ctl.selectRow(h.row);
        onContextMenu(e.clientX, e.clientY);
      }}
      onKeyDown={onKeyDown}
      onCopy={clip(false)}
      onCut={clip(true)}
      onPaste={onPaste}
    >
      <div style={{ position: 'relative', width: totalW, height: totalH }}>
        <div style={{ position: 'sticky', top: 0, zIndex: 4, height: HEADER_H, width: totalW }}>
          {colHeaders}
          <div
            style={{
              ...hdrStyle(false),
              position: 'sticky',
              left: 0,
              width: ROW_HEADER_W,
              height: HEADER_H,
              zIndex: 6,
            }}
          />
        </div>
        {freeze > 0 && (
          <div
            style={{
              position: 'sticky',
              top: HEADER_H,
              zIndex: 3,
              height: freeze * ROW_H,
              marginBottom: -freeze * ROW_H,
              width: totalW,
              background: 'var(--los-bg)',
            }}
          >
            <div style={{ position: 'absolute', left: ROW_HEADER_W, top: 0 }}>{frozenCells}</div>
            <div
              style={{
                position: 'sticky',
                left: 0,
                width: ROW_HEADER_W,
                height: freeze * ROW_H,
                zIndex: 2,
              }}
            >
              {Array.from({ length: freeze }, (_, r) => rowHeader(r))}
            </div>
          </div>
        )}
        <div
          style={{
            position: 'sticky',
            left: 0,
            zIndex: 2,
            width: ROW_HEADER_W,
            height: bounds.rows * ROW_H,
          }}
        >
          {rowHeaders}
        </div>
        <div
          style={{
            position: 'absolute',
            left: ROW_HEADER_W,
            top: HEADER_H,
            width: totalW - ROW_HEADER_W,
            height: bounds.rows * ROW_H,
          }}
        >
          {bodyCells}
          <div
            style={{
              position: 'absolute',
              ...selRect,
              background: 'var(--los-accent-dim)',
              border: '1px solid var(--los-accent)',
              pointerEvents: 'none',
              boxSizing: 'border-box',
              zIndex: 1,
            }}
          />
          {editing && (
            <input
              ref={input}
              aria-label="Cell editor"
              value={edit.draft}
              onInput={(e) => ctl.setDraft((e.currentTarget as HTMLInputElement).value)}
              onBlur={() => {
                if (ctl.edit.value && !ctl.edit.value.fromBar) ctl.commitEdit('none', false);
              }}
              onKeyDown={(e) => {
                e.stopPropagation();
                if (e.key === 'Enter') {
                  e.preventDefault();
                  ctl.commitEdit(e.shiftKey ? 'up' : 'down');
                } else if (e.key === 'Tab') {
                  e.preventDefault();
                  ctl.commitEdit(e.shiftKey ? 'left' : 'right');
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  ctl.cancelEdit();
                }
              }}
              style={{
                position: 'absolute',
                left: offs[a.col],
                top: a.row * ROW_H,
                width: Math.max(widths[a.col] as number, 120),
                height: ROW_H,
                zIndex: 3,
                boxSizing: 'border-box',
                padding: '0 6px',
                background: 'var(--los-bg)',
                color: 'var(--los-fg)',
                border: '2px solid var(--los-accent)',
                outline: 'none',
                font: 'inherit',
              }}
            />
          )}
        </div>
      </div>
    </div>
  );
}
