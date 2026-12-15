# palette: design round 3 (rich rows, previews, states)

Scope: the look of `magic-palette` (`ui/*`, theme in `palette_core::theme`) after the design plan
(`palette-design-plan.md`, T0-T11) and palette-7 lane B. Constraints that shape every item: Blitz
0.3 CPU paint, no animation (paint reuse: `Painter::paint_kept`, every look change is a DOM
mutation), perf budgets of `tests/perf.rs` / `palette-8-size.md`, WCAG AA contract over 13 themes,
default theme `kaihuman` (flat, mono, radius 0, no icon tiles).

## 1. What the good launchers do (study)

Sources: Raycast, Alfred, Spotlight (macOS 26), Linear / VS Code / GitHub cmd-K, Arc command bar,
Superhuman, Vicinae, Walker, Anyrun (own use and their docs/screenshots; no code read).

| topic          | pattern (who)                                                                                                                                                                    | magic today                                   |
| -------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------- |
| layout         | one input, one list, one footer; split detail on the right only inside a mode (Raycast, Spotlight, Vicinae)                                                                      | same (lane B)                                 |
| hierarchy      | title 13-15/500, subtitle dimmer and smaller, accessories right-aligned and dimmest (Raycast, Linear)                                                                            | same                                          |
| rich rows      | **accessories** on the right: text/date, tag, icon, keycap, **progress ring/meter** (Raycast `List.Item.Accessory`, Vicinae); status dots for CI/PRs (GitHub, Linear)            | badge + tone dot; meter missing (block chars) |
| icons          | real app icons for apps, one consistent glyph set per mode (Raycast SF-like set, Walker/Anyrun icon themes); monograms only as a fallback                                        | monogram tiles (card), none (flat)            |
| grouping       | section headers in small caps with a **count** (Raycast "Results 12", Alfred), frecency group first                                                                              | headers, no count                             |
| keyboard hints | footer = primary action + `Actions ⌘K`; keycaps outlined; per-row shortcut only on the selected row (Raycast, Linear, VS Code)                                                   | same                                          |
| preview        | markdown with headings, code blocks, quotes, lists, key/value metadata block under the text, images (Raycast `Detail`, Spotlight)                                                | headings, lists, inline code, kv; no blocks   |
| states         | skeleton rows after ~150 ms, empty state with icon + one hint, errors inline as a toned row, **toasts** in the footer for action results (Raycast HUD/Toast)                     | all present (design plan T6/T7)               |
| motion         | short fades/scale on show, selection slides (Raycast, Arc); Linear and Superhuman feel fast because of zero-latency keys, not motion                                             | none by design (paint reuse, perf)            |
| accessibility  | AA text contrast incl. on the selection, focus visible without colour (bar/outline), reduced motion respected (nothing to reduce here), never colour-only status (glyph or text) | contract test, bar, tone dot + title text     |
| "rich" feel    | density of _meaningful_ secondary data (time ago, counts, meters, status), consistent right column, crisp keycaps; not decoration                                                | right column mostly empty                     |

Takeaway: the cheapest wins that read as "rich" are right-column accessories with real data
(meters, counts, status) and a better preview body; icons are the biggest single visual gap but the
most expensive (image decode, icon-theme lookup, flat look has no tile column).

## 2. Plan (priority order)

| #   | item                                                                                                              | cost / risk                                                          | status       |
| --- | ----------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- | ------------ |
| D1  | `meter` accessory: proto `Item.meter {value, mark?, tone?}` → `Row.meter`, 64 px track, fill + tick; `>u` uses it | 1 pooled span per row, width via inline style; no new deps           | **done**     |
| D2  | section header count (right-aligned, only when the section is complete: next header seen or the list is not cut)  | text write per header                                                | **done**     |
| D3  | preview/detail markdown: fenced code blocks, `**bold**`, `>` quotes, `---` rules, ordered lists                   | pure `md_to_html`, CSS only                                          | **done**     |
| D4  | per-mode glyph set (curated symbols per built-in mode) in the mode chip and card tiles instead of monograms       | font coverage of symbols in Blitz unverified (spike D1 not run)      | next         |
| D5  | app icons for `apps` / `windows` (`Item.image {name}` → icon theme lookup, PNG/SVG decode, cache by name+size)    | Blitz `<img>` from memory, decode off-thread, +RSS; cap `row_images` | next (spike) |
| D6  | text accessory (`Item.accessory`, e.g. "3d ago") as its own dim right column, separate from the badge             | proto field + Fit room                                               | next         |
| D7  | `>pr` CI dot per check in the preview kv (✓ ✗ ●), `>u` meter tone also in the waybar text                         | mode-only                                                            | later        |
| D8  | preview images (`![alt](file)` local only)                                                                        | same decode path as D5                                               | later        |

Not planned: show/hide or selection animation (breaks paint reuse; Linear/Superhuman show speed
matters more), hover previews, background blur (`blur` stays an unsupported theme key).

## 3. Result (D1-D3)

- `palette_core::proto::Meter` (`clamped()`), `Row.meter`; protocol doc row added. `rows::ROW_HTML`
  gets `.sec > .sn + .sc` and `.mtr > .mf + .mk`; `rows::{section_count, meter_css}` are pure and
  tested; `RowNodes` skips style writes when the meter is unchanged. `ellipsis::METER` (76 px)
  joins the title budget. Colours: fill `--mark` (UI mark, ≥ 3:1) or the tone's `-t` variant, track
  `--edge`, tick `--fg`; tone is never the only cue (the title carries the percentage).
- `>u`: title = label + `NN%` + `pace NN%` (the block-character bar is gone, also from `query`
  output), meter tone warn ≥ 75 %, bad ≥ 90 %.
- Tests: `ui_section_count_and_meter` (snapshot + a paint diff proving the inline width reaches
  Blitz), `section_count_table`, `meter_css_table`, `md_table` (+9 cases), usage meter tests.
- Screenshots regenerated (`preview.png` shows the meters, new `github.png`).

Deviations: no real icons this round (D4/D5 need a font/decode spike first); no new toast work
(toasts already exist from the design plan T7).
