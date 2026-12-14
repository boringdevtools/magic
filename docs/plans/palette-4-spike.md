# palette, round 4: spike T0.4 (textarea, IME, 4K paint)

Input: `palette-3-plan.md` T0.4, `palette-2-eval.md` R5 and R11. Output: numbers and the editor-view
decision T3.3 follows. Marks as in round 2: **[V]** run here 2026-12-11, **[U]** not verifiable here.

Setup [V]: throwaway crate (not committed), `cascivo-blitz =0.1.0` (`screenshot` feature only),
`blitz-dom`/`blitz-html`/`blitz-paint`/`blitz-traits =0.3.0-beta.6` (parley 0.13), `anyrender 0.15`,
`anyrender_vello_cpu 0.19` (no default features), `smithay-client-toolkit 0.21.1`, `wayland-client
0.31.14`. Release, thin LTO, 4 vCPU, no GPU. Wayland: sway 1.9 headless (`WLR_BACKENDS=headless`,
pixman), output `HEADLESS-1 mode 3840x2160 scale 2`; check with `grim`.

## 1. `<textarea>` editing [V]

Driven through `Document::handle_ui_event` (`UiEvent::KeyDown/KeyUp/Paste/Ime`) with a test
`ShellProvider` that records the clipboard.

| Case                                                                            | Result                                                                                                     |
| ------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| Type, Enter = newline                                                           | pass                                                                                                       |
| Select: Ctrl+Shift+Left (word), Shift+Home/Up, Ctrl+A                           | pass                                                                                                       |
| Copy / cut (Ctrl+C/X → `ShellProvider::set_clipboard_text`)                     | pass                                                                                                       |
| Paste (Ctrl+V → `request_clipboard_text`; shell answers `UiEvent::Paste(text)`) | pass; async by design, the shell owns the clipboard read                                                   |
| Ctrl+Backspace / Ctrl+Delete (word)                                             | pass                                                                                                       |
| **Undo / redo (Ctrl+Z / Ctrl+Shift+Z)**                                         | **missing**: no arm in `blitz-dom` `node/text.rs`, no undo in parley 0.13 `PlainEditor`                    |
| PageUp / PageDown                                                               | missing (ignored)                                                                                          |
| CJK preedit: `Ime(Preedit("にほ", Some((6,6))))` → `Commit("日本語")`           | pass: compose range set during preedit, underlined + caret in the PNG; commit replaces it, compose cleared |
| `Ime(DeleteSurrounding)`                                                        | ignored (`// TODO` in blitz-dom)                                                                           |

## 2. Large text [V]

Line = 75 bytes, caret at the end of a `<textarea>` filling an 800x520 CSS viewport at scale 2. "key" =
key event + `resolve`; "paint" = `paint_scene` + `render_to_vec` of the whole viewport.

| Lines | key avg (ms) |                               paint avg (ms) |
| ----: | -----------: | -------------------------------------------: |
|    50 |         0.76 |                                           15 |
|   200 |          2.1 |                                           31 |
|   500 |          5.3 |                                           56 |
|  1000 |         11.4 |                                           96 |
|  2000 |         23.0 |                                          159 |
|  5000 |        52-54 | 257-305 (caret at end), 471 (caret at start) |

- Both grow linearly with the whole text: ~0.011 ms/line to edit (parley relayouts the full text on
  every edit), ~0.06 ms/line to paint (blitz-paint draws every glyph run of the input, no culling to
  the visible scroll window).
- 5k lines: key → pixels 308 ms avg, 522 ms with the caret at the start; T3.3's budget is ≤ 8 ms:
  40-65x over. Doc build + first resolve 75-84 ms; paste of 395 kB 53 ms; Ctrl+A and arrows ≤ 0.13 ms.

## 3. Panel paint at 3840x2160, scale 2 [V]

| Measurement                                                                             | Result                                                   |
| --------------------------------------------------------------------------------------- | -------------------------------------------------------- |
| Offscreen, full output 3840x2160 (`paint_scene` + `render_to_vec`)                      | 14.7-17.9 ms avg, p95 21-26 ms                           |
| Offscreen, panel document 1440x920 px (720x460 CSS), resolve + paint per key            | 1.3-3.1 ms avg, p95 ≤ 4.8 ms                             |
| Layer shell on headless sway, configure                                                 | 1920x1080 logical, `set_buffer_scale(2)` → 3840x2160     |
| Layer: first frame, full paint / RGBA→ARGB swizzle into 2 buffers / commit → frame done | 22-25 ms / 70-89 ms / 18-23 ms; start → frame 128-151 ms |
| Layer: per key, resolve + panel paint + swizzle into the reused buffer                  | 4.8-7.9 ms avg, p95 8-12 ms (swizzle 1.8 ms)             |
| Layer: commit → frame done (compositor pacing, 60 Hz)                                   | 10-14 ms avg                                             |
| Layer: two `SlotPool` buffers, alternate; wait for release                              | 0 ms in 60 frames                                        |
| `grim` of the output                                                                    | panel visible over a dimmed backdrop                     |

Findings for the shell:

- `blitz_paint::paint_scene(scene, doc, scale, w, h, x_offset, y_offset)` **adds** the offsets to
  the root translate (`u32`, so no negative shift): it cannot paint a sub-rectangle of a larger
  document. The panel must be its own document, viewport = panel size (`#panel { margin: 0 }`), and
  the shell places it at `(x, y)` in the buffer. The first attempt (panel rect via offsets) painted
  nothing.
- Never paint or swizzle the full 4K output through vello: the dim backdrop is a constant ARGB fill
  done by the shell (a full-buffer swizzle loop cost 35-45 ms per buffer). Then show → frame is panel
  paint + fill + commit, inside the 30 ms budget on paper [U: not measured in that form].
- vello_cpu gives premultiplied RGBA; `wl_shm` ARGB8888 (little endian) needs a B/R swap; 1.8 ms for
  1440x920.
- Not covered [U]: fractional scale (`wp_fractional_scale_v1`), real keyboard / `zwp_text_input_v3`
  (headless sway has no seat), Hyprland, GPU, multi-output.

## 4. Decision: R2 fallback for the editor view

**The editor view is not built in Blitz.** `kind = "editor"` opens `$VISUAL` / `$EDITOR` (fallback
`vi`) in the configured `terminal` on the autosave file. Reasons: 5k-line key → pixels is 40-65x over
budget and grows linearly from 500 lines on (5 + 56 ms); no undo; no PageUp/PageDown. Upstream gaps
for section 9 of round 2: textarea undo, glyph culling to the scroll window, incremental relayout,
`DeleteSurrounding`, negative paint offsets.

What T3.3 builds instead (sync logic of T4.10 unchanged, R5):

- `open_toplevel` → spawn the terminal argv (palette-core `fx` terminal builder) with window title
  from the manifest (`kaihuman-braindump`, so existing WM float rules still match) running the editor on
  `<id>.md`; no Blitz toplevel, no `shell/toplevel.rs` window code on either shell.
- File watch (inotify, else 1 s mtime poll) → `editor.changed` with the file text, debounced 400 ms;
  editor process exit → `editor.hidden` with the final text. `editor.text` from the plugin while the
  editor is open is written only if the file is unchanged since the last read, else dropped with a
  status toast (no clobbering the user's buffer).
- Plugin editor keys (Ctrl+N, Ctrl+O switcher, Ctrl+Enter, Ctrl+I promote, Ctrl+S save-as) cannot
  reach a foreign editor: they become palette actions on the braindump items (`d` mode) and the
  `list[]` switcher opens as a normal palette list. Host Ctrl+F find is the editor's own search.
- Gate changes from "key → frame ≤ 8 ms" to: spawn → editor visible on headless sway (`foot` + `vi`),
  write → `changed` ≤ 400 ms + debounce, exit → `hidden` (smoke test).

Blitz `<input>` stays the right tool for the palette input and prompt fields (single line, a few
hundred bytes: well under 1 ms per key). The IME path works for them: T1.5 forwards
`zwp_text_input_v3` preedit/commit as `UiEvent::Ime(Preedit/Commit)`; Ctrl+V triggers
`request_clipboard_text`, so the shell must answer with `UiEvent::Paste`.
