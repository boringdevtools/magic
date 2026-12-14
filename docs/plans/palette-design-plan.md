# palette: visual design and UX plan (design round)

Scope: the look of `magic-palette` (`crates/magic-palette/src/ui/*`, theme data in
`palette_core::theme`). No behaviour is decided here: where a visual needs new behaviour (actions
panel, split detail, hover) the item says **shared with round 4 plan** (feature study
`docs/plans/palette-5-study.md`); this plan owns only the pixels. No code changed in this round.

Grounding: `docs/screenshots/*.png` (mock mode, headless sway, scale 2), `ui/theme.rs` CSS,
`ui/rows.rs`, `ui/doc.rs`, `ui/edit_css.rs`, `docs/plans/palette-ux-parity.md`. Mockups (Chromium,
not Blitz): `docs/design/palette-list-actions-dark.png`, `palette-split-detail-light.png`, source
`palette-mockup.html` (`?t=dark|light&v=A|B`). Contrast numbers: WCAG 2.1 ratios computed from
`PALETTES` for all 12 themes.

## 1. Findings (current look)

| #   | finding (screenshot)                                                                                                                                                                                                 | severity |
| --- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------- |
| F1  | Section header sits inside `.row`, so `.row.sel` paints the selection behind the header too: the first row of every section looks 66 px tall with the header "selected" (`root`, `preview`, `business`, all themes). | bug      |
| F2  | Icon column (26 px) is always empty: no row sends `icon`; titles start at x=85 with a dead gutter (`root`, `prompts`).                                                                                               | high     |
| F3  | Footer is empty or one muted word (`root`: nothing; `prompts`: "Prompts"). No action hints, no count, no key legend. Raycast/PowerToys always show the primary action + "Actions" there.                             | high     |
| F4  | Selection is colour only and full-bleed. `selection` vs `bg` contrast is 1.0 (brutalist) to 2.0 (terminal): in brutalist the selected row is invisible.                                                              | high     |
| F5  | Text contrast below AA 4.5: `accent` as text (chip, match highlight, links) on `bg` in brutalist 1.3, warm 2.1, pastel 3.0; on `selection` in 9 of 12 themes (1.3 - 4.2).                                            | high     |
| F6  | `muted` subtitle on `selection` below 4.5 in 10 of 12 themes (2.9 - 4.3; only brutalist passes).                                                                                                                     | high     |
| F7  | Badge text (tone colour on `surface2`) below 4.5: warning in 7 light themes (1.8 - 3.4), success in arcade/flat/light/minimal/pastel/warm (2.6 - 4.3), info in pastel/minimal/warm.                                  | medium   |
| F8  | Loading = empty list + "Ideas · Loading..." in the footer (`loading`); empty state = one plain row; errors = red title only. No shape, no icon.                                                                      | medium   |
| F9  | Hierarchy is flat: title 15/400, subtitle 12, hint 12, section 12 uppercase without tracking; match highlight is 700 weight + accent (jumps the line width); hint "↵ copy" is plain text.                            | medium   |
| F10 | `border` vs `bg` is 1.2 - 1.5 in 8 themes: bar/footer hairlines and the editor scrollbar thumb (`--line`) nearly vanish; panel edge relies on the dim backdrop.                                                      | low      |
| F11 | Density changes bar/footer only, `font_size` changes text but rows stay 44 px (`ROW_H` const): at `font_size = 24` two lines overflow the row.                                                                       | medium   |
| F12 | Editor (`editor`): no chrome at all, empty 26 px footer, text starts 14 px from the window edge and runs the full window width, markdown markers have the weight of the text, no current-line cue.                   | medium   |
| F13 | Usage bars are drawn with block characters in the title (`preview`): fine for now, noted as a candidate for a real `progress` accessory (shared with round 4 plan).                                                  | low      |
| F14 | Prompt view: "Step 1 of 3" as body text, choices 34 px without icon or key hint; detail view has no header/back cue and no footer hints.                                                                             | low      |

Conventions compared: Raycast (inset rounded selection, 20 px app icon, accessories right, footer
= primary action + `Actions ⌘K`, actions panel anchored bottom-right with filter), Spotlight
(large input, split preview right), PowerToys Run (icon + two lines, plugin name as dim subtitle,
shortcut keycaps). Kept from the current design: 720 x 460 panel, 56 px bar, 44 px rows, 8 rows,
no show/hide animation, glyph-only (no bitmaps).

## 2. Design tokens

### 2.1 Type scale (all from `--fs`, default 15; `font_size` 10 - 24 scales everything)

| token    | value                                                                       | at 15 | use                                            |
| -------- | --------------------------------------------------------------------------- | ----- | ---------------------------------------------- |
| `--t-xs` | `fs - 4` (min 10)                                                           | 11    | section header, keycap, badge                  |
| `--t-sm` | `fs - 3` (min 10)                                                           | 12    | subtitle, footer, count, metadata              |
| `--t-md` | `fs - 2`                                                                    | 13    | actions panel rows, detail key/value, find bar |
| `--t-lg` | `fs`                                                                        | 15    | row title, prompt label, choice                |
| `--t-xl` | `fs + 1`                                                                    | 16    | detail / prompt title                          |
| `--t-in` | `round(fs * 1.2)`                                                           | 18    | input bar                                      |
| weights  | 400 body, 500 row title, 600 section/badge/chip/match/detail title (no 700) |       |                                                |

Line heights: one-line elements = their box height; detail body 1.5; editor rows `ed-row`.

### 2.2 Space, size, radius (CSS px; density compact / normal / comfortable)

| token         | compact                                                     | normal | comfortable | notes                                                         |
| ------------- | ----------------------------------------------------------- | ------ | ----------- | ------------------------------------------------------------- |
| `--bar-h`     | 46                                                          | 56     | 62          | unchanged                                                     |
| `--foot-h`    | 28                                                          | 32     | 34          | was 26/30/32; holds keycaps                                   |
| `row_h`       | 36                                                          | 44     | 52          | new: density now changes rows; × `fs/15`, rounded to even     |
| `sec_h`       | 22                                                          | 24     | 28          | was 22                                                        |
| `--list-pad`  | 6 8                                                         | 10 8   | 12 8        | list top/bottom, left/right                                   |
| `--row-pad-x` | 10                                                          | 10     | 12          | inside the selection rect                                     |
| `--ico`       | 20                                                          | 24     | 28          | icon tile; gap to text 12                                     |
| `--r-panel`   | `radius` (12)                                               |        |             | theme `radius` 0 - 32                                         |
| `--r-row`     | `min(radius, 8)`                                            |        |             | selection rect, choices, actions panel rows (6)               |
| `--r-ctl`     | `min(radius, 6)`                                            |        |             | chip, icon tile, code, find bar                               |
| `--r-key`     | `min(radius, 4)`                                            |        |             | keycap; badge = pill (`h/2`), 0 when `radius = 0` (brutalist) |
| keycap        | h 18, min-w 18, pad 0 4, 1 px `--edge` border, `--bg2` fill |        |             |                                                               |
| badge         | h 18, pad 0 7                                               |        |             |                                                               |
| panel         | 720 x 460, 1 px `--edge` border (was `--line`)              |        |             | size unchanged                                                |

Row height stays fixed per theme (the window maths in `rows::window` needs it): a selected row is
`row_h - 2` tall with 1 px margin top/bottom. Normal density: list area 352 = 8 rows, as today;
`LIST_H = PANEL_H - bar - foot - 2 (hairlines) - list-pad*2`, rounded down to rows.

### 2.3 Colour: base roles and derived tokens

The 15 cascivo roles stay the only theme input. New **derived** tokens are computed once in
`Theme` (pure function, no per-theme tables): `ensure(c, on, 4.5)` mixes `c` toward `fg` in 5 %
steps until the WCAG ratio against `on` is reached; `mix(a, b, t)` is a linear sRGB mix.

| CSS var                                  | definition                       | replaces / use                                                      |
| ---------------------------------------- | -------------------------------- | ------------------------------------------------------------------- |
| `--accent-t`                             | `ensure(accent, bg, 4.5)`        | accent as text on bg: chip, match highlight, links, h1/h2           |
| `--accent-ts`                            | `ensure(accent, selection, 4.5)` | the same on a selected row                                          |
| `--dim-s`                                | `ensure(muted, selection, 4.5)`  | subtitle, hint, keycap text on a selected row                       |
| `--ok-t` `--warn-t` `--bad-t` `--info-t` | `ensure(tone, surface2, 4.5)`    | badge, toast and `.row.bad` text                                    |
| `--mark`                                 | `ensure(focus, bg, 3.0)`         | 3 px selection bar (non-colour-only cue, F4)                        |
| `--edge`                                 | `border_strong`                  | panel outline, keycap border, scrollbar thumb, actions panel border |
| `--hov`                                  | `mix(bg, fg, 0.06)`              | pointer hover row, editor current line                              |
| `--scrim`                                | `bg` at alpha 0.55               | list behind the actions panel                                       |
| `--foot-bg`                              | `surface`                        | footer strip, actions panel fill                                    |

Unchanged: `--bg --panel --bg2 --sel --fg --dim --line --accent --accent-fg --hit --hitc`.
Overrides in `palette.toml` apply before derivation, so a user accent is also made readable.

Values the derivation yields where the base role fails (others are the base colour unchanged):

| theme     | `--accent-t` | `--accent-ts` | `--dim-s` | `--ok-t`¹ | `--warn-t`¹ |
| --------- | ------------ | ------------- | --------- | --------- | ----------- |
| arcade    | =            | `#ab0c19`     | `#4f5460` | `#008021` | `#916407`   |
| brutalist | `#777002`    | `#777002`     | =         | =         | `#906201`   |
| corporate | =            | `#0a56a3`     | `#51565b` | =         | `#946606`   |
| cyberpunk | =            | `#f067e9`     | `#a59ab8` | =         | =           |
| dark      | =            | `#25a2f9`     | `#979ca5` | =         | =           |
| flat      | =            | `#00671a`     | `#555555` | =         | `#9b6800`   |
| light     | =            | `#015c9f`     | `#565a63` | `#3a7f40` | `#8f6724`   |
| midnight  | =            | `#a792fe`     | `#a0a2ad` | =         | =           |
| minimal   | =            | =             | `#504d46` | `#367f3c` | `#916825`   |
| pastel    | `#b25288`    | `#87456d`     | `#655a66` | `#0e8264` | `#986c30`   |
| terminal  | =            | =             | `#9bba9f` | =         | =           |
| warm      | `#956924`    | `#805a20`     | `#706458` | `#3d8040` | `#956924`   |

¹ computed against `bg`; the implementation ensures against `surface2` (the badge fill) and the
test in T1 is the source of truth, not this table. Brutalist's yellow accent stays as the
**fill** of the selection bar candidate only if it reaches 3:1; otherwise `--mark` falls to `fg`.

Contrast contract (test, every theme and after overrides): text pairs ≥ 4.5 (`fg/bg`, `fg/sel`,
`dim/bg`, `dim-s/sel`, `accent-t/bg`, `accent-ts/sel`, tone-t/`bg2`, keycap text/`bg2`), non-text
≥ 3.0 (`mark/bg`, `mark/sel`, caret/`bg`). Hairlines (`--line`) are decorative and exempt.

## 3. Component spec

Numbers are normal density, `fs` 15. See the two mockups.

**Panel.** 720 x 460, `--r-panel`, 1 px `--edge`. No shadow (CPU paint; the dim backdrop already
separates it). Column: bar, body, footer.

**Input bar** (56). Padding 0 16. Mode chip: h 24, pad 0 8, `--r-ctl`, fill `--bg2`, text
`--accent-t` `--t-sm`/600, gap 10. Input `--t-in`/400; placeholder `--dim`; caret 2 x 22
`--accent` (already ≥ 3:1 except brutalist/warm: use `--mark`). Right slot (new node `#cnt`,
`--t-sm` `--dim`): result count `2 of 7` when the list is longer than the window; while loading it
shows `…` (see Loading). Prompt steps move here as `2 / 3` (F14).

**Section header.** Own block, never inside the selected rect (F1): h 24, pad 0 10 (text aligns
with the icon tile's left edge, x = 18), `--t-xs`/600, uppercase, letter-spacing 0.04em, `--dim`.
First header has no extra top gap; later headers get none either (fixed heights).

**Row** (44 slot, 42 rect, `--r-row`, pad 0 10). Left to right:

1. Icon tile 24 x 24, `--r-ctl`, fill `--bg2`, glyph `--t-sm`/600 `--dim`, centred. Content: row
   `icon` if set, else the mode prefix or first letter of the section, uppercase (monogram
   fallback, F2). Selected: glyph `--accent-ts`. `tone = bad`: glyph `!` in `--bad-t`.
2. Text column, gap 12, flex 1: title `--t-lg`/500 `--fg`, one line, ellipsis; subtitle `--t-sm`
   `--dim` (selected `--dim-s`), 1 px below, ellipsis. No subtitle: title centred vertically.
   Match highlight: `--accent-t` (selected `--accent-ts`) at 600, no size change.
3. Accessories, right aligned, gap 8, never shrink: badge (pill, fill `--bg2`, tone text `-t`,
   `--t-xs`/600), then on the selected row only the default-action hint as `Label` + keycap(s)
   (`Copy ↵`; label `--dim-s` `--t-sm`), then chevron `›` for `children` (`--dim`).
   Compact density: the hint label is dropped, keycap stays.

States: default transparent; **selected** fill `--sel` + 3 x 22 `--mark` bar at the left edge
(radius 2, vertically centred); **hover** fill `--hov` (pointer rows: shared with round 4 plan;
hover never moves the selection); **pressed** = selected; **disabled** (future) title `--dim`, no
hint. Keyboard focus is always the selected row: no separate focus ring in the list.

**Footer** (32, fill `--foot-bg`, top hairline, pad 0 12 0 16, `--t-sm`). Left: status text
`--dim` (mode label; `Mode · Loading…`; toast replaces it, tone text `-t`, with a leading tone
glyph `✓ ! ✕ i` so tone is not colour only). Right: action hints, each `Label` (`--fg`/500) +
keycaps, gap 14; order: primary action of the selected row, optional second (`Preview ⇥` /
`Open ›`), 1 x 14 `--edge` separator, `Actions Ctrl K`. Keys are written for the platform
(`Ctrl`/`⌘`). Hint content per state: list = above; prompt = `Next ↵ · Back Esc`; detail =
`Back Esc` + primary; empty list = `Close Esc`. The hint data (labels, keys) comes from the
engine: **shared with round 4 plan**; until then the footer derives `row.hint` + static keys.

**Empty state.** Centred block at y = 96 in the list area: glyph tile 40 x 40 (`--bg2`,
`--dim`, mode monogram), title `--t-lg`/500 (`No matches for “query”`), text `--t-sm` `--dim`
(plugin `empty_text`, or a tip: `Type > for modes`). No rows are drawn.

**Loading.** First 150 ms: nothing changes (no flash; the timer already exists for debounce).
After that: 3 static skeleton rows (tile + two bars 40 % / 60 % wide, fill `--bg2`, no shimmer)
and `…` in the bar's right slot. When stale rows exist they stay, at full opacity; only the `…`
shows. No spinner.

**Error.** Row tone `bad`: icon tile `!`, title `--bad-t`, subtitle = what to do (`Retry in 12
min · showing cached results`). Plugin crash/auth errors: the same row shape pinned as the first
row of its section. Toast: footer left, tone glyph + text, cleared on the next key (as today).

**Detail / preview.** Two layouts, same typography: title `--t-xl`/600; meta line `--t-sm`
`--dim`; body 14 (`fs - 1`) at 1.5; `code` 13 mono on `--bg2` `--r-key`; links `--accent-t`;
key/value table rows 24 high, key column 90 `--dim` `--t-sm`, 1 px `--line` between.
(a) Full view (exists): pad 14 22, footer `Back Esc`. (b) Split preview (new look): list 328
wide, detail 392 with a 1 px `--line` divider, pad 14 18; in split mode rows hide the hint label
and truncate earlier. When split opens and what the plugin sends: **shared with round 4 plan**.

**Actions panel** (Raycast-like; look only, behaviour **shared with round 4 plan**). Anchored
right 8, bottom = footer + 8; width 300; fill `--foot-bg`; 1 px `--edge`; radius
`min(radius, 10)`; pad 6. Header: selected row title, `--t-xs`/600 `--dim`, pad 4 8 6. Rows 32,
`--r-ctl`, `--t-md`, title left, keycaps right; selected = `--sel` (no bar); destructive actions
`--bad-t` after a 1 px `--line` separator. Max 8 rows, then the window scrolls. Filter field at
the bottom: 30 high, top hairline, placeholder `Filter actions…`; the caret moves there while the
panel is open. The list behind is covered by `--scrim`. Footer hint flips to `Close Esc`.

**Prompt view.** Pad 14 22. Title `--t-xl`/600; label `--t-lg`; error: `✕` + text `--bad-t`,
`--t-sm`; choices 36 high, `--r-row`, pad 0 10, selected `--sel` + `--mark` bar, number keycap
`1`-`9` right (key behaviour: shared with round 4 plan). Step counter in the bar's right slot.

**Editor window.** Column: text area, footer. Text area: pad 16 20; text column max 84 ch,
centred when the window is wider; mono `fs - 1` (14); row height `ed-row` = 22 (was 20);
placeholder `--dim`. Markdown: h1/h2 `--accent-t` 600, h3 `--info-t` 600, markers (`#`, `**`,
backticks, list bullets, fences) `--dim`, quote `--dim` with a 2 px `--edge` left bar, code lines
`--ok-t` on `--bg2` full-row fill. Current line: `--hov` fill. Selection `--sel`; find matches
`--hit`, current `--hitc` (check: `fg` on `--hitc` ≥ 4.5, else text `fg` on a `mix(bg, warning,
0.35)` fill). Scrollbar thumb 6 wide, `--edge` (was `--line`, F10), only while scrollable. Find
bar: right 16, top 8, h 30, `--r-ctl`, `--foot-bg`, 1 px `--edge`, count `--dim`, keycaps `↵ ⇧↵
Esc`. Footer 28, `--foot-bg`: left `title` + `●` when unsaved (`--warn-t`) / `Saved` (`--dim`) /
`read-only` (`--warn-t`); right `Ln 3, Col 14 · 124 words`, then hints `Find Ctrl F · $EDITOR
Ctrl E`. The mode switcher overlay (`#sw`) takes the actions-panel look (fill, border, radius).

**Motion.** Budget: key → paint p95 ≤ 8 ms, 0 wakeups hidden. Decision: **no tweened
animation**. Selection, view switch, panel show/hide and the actions panel are instant (matches
Raycast's list and the parity doc). Only time-based visual: the 150 ms loading delay and the
existing caret (static, no blink). Rationale: every tween frame is a full-panel CPU paint (3 - 6
ms at 2x) and a timer wake; none of it survives the "feels instant" goal. Revisit only with
per-row damage.

**Accessibility.** Contrast contract in 2.3. Every state has a non-colour cue (bar, glyph, `●`,
keycap). `font_size` scales type and row height together (F11); `density` scales rows. Minimum
pointer target = row (≥ 36 high). No information is hover-only. Screen-reader exposure
(AccessKit) is out of scope here (noted for the feature study).

**HiDPI.** All sizes are CSS px; hairlines stay 1 CSS px. Even sizes for rows/tiles so 1.5x lands
on whole pixels (44 → 66, 24 → 36; 3 px bar → 4.5: acceptable, anti-aliased). Icons are font
glyphs or monograms: no bitmaps. Panel origin is snapped to physical pixels by the shell
(verify at 1.5). Screenshots at scale 1 and 2 are the acceptance set; fractional scale stays in
the "unverified" list until run on a real output.

## 4. Implementation plan

Rules for every task: test first; `src/ui/` only unless a file is named; no proto/manifest
changes (those belong to the round 4 plan); after the task run
`cargo nextest run -p magic-palette`, `cargo test --release -p magic-palette --test perf --
--ignored --nocapture` (budgets: list p95 ≤ 8, max ≤ 16 ms at @1 and @2; hidden wakeups 0) and
`bash scripts/palette-screenshots.sh`; commit the regenerated PNGs with the task.

| task | what                                                                                                                                                                                                                   | files                                                                                                                | tests / acceptance                                                                                                                                                                                                           |
| ---- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| T0   | Spike (no merge): which CSS the pinned Blitz paints: `text-overflow: ellipsis`, `letter-spacing`, `border-radius` on a flex child, absolute child for the bar, `position:absolute` overlay over the list, alpha fills. | scratch test in `tests/ui/`                                                                                          | one PNG per feature via `shot`; write results into this file's section 5. Fallbacks: ellipsis → clip (today), `::before` bar → a real `<span class="bar">` node, overlay → sibling view.                                     |
| T1   | Derived colour tokens + contrast contract.                                                                                                                                                                             | `ui/theme.rs` (+ `palette_core::theme::tokens` names)                                                                | unit: `ensure`/`mix`/WCAG ratio tables; `contrast_contract_all_themes` (pairs of 2.3, 12 themes + one override case); `vars()` contains the new names. Screenshots: no visible change yet.                                   |
| T2   | Section header out of the selected rect (F1): row slot = `sec` + `main`, `.sel` on `.main`; inset rounded selection + `--mark` bar.                                                                                    | `ui/doc.rs` skeleton, `ui/rows.rs`, `ui/theme.rs`, `ui/edit_css.rs` (shared row rules → one `row_css()` fn)          | `Snapshot` unchanged; new ui test: selected first-of-section row → header node has no `sel` ancestor; `row_at` hit-test table still passes; all screenshots regenerate (root, business show the fix).                        |
| T3   | Type scale + row anatomy: `--t-*` vars, title 500, subtitle colours on selection, match highlight 600 `--accent-t(s)`, badge pill with `-t` text, hint = label + keycap node(s), chevron.                              | `ui/theme.rs`, `ui/rows.rs`, `ui/doc.rs`                                                                             | unit: `hint_parts("↵ copy") == ("Copy", ["↵"])` table (pure); snapshot `hint` text unchanged for `query --json`; screenshots `prompts`, `theme-*`.                                                                           |
| T4   | Icon tile + monogram fallback (pure `monogram(row, mode_prefix)`).                                                                                                                                                     | `ui/rows.rs`, `ui/list.rs` (pass the mode prefix)                                                                    | unit table (icon set / prefix / section / empty / non-ASCII first char); screenshots: no empty gutter.                                                                                                                       |
| T5   | Metrics from the theme: `row_h`, `sec_h`, `list_h` computed from density + `fs`; `rows::window` takes a `Metrics` value instead of consts; density changes rows.                                                       | `ui/theme.rs`, `ui/rows.rs`, `ui/list.rs`, `app.rs` page size (8 → `metrics.page`)                                   | `window_table` re-run for 3 densities and `fs` 10/15/24; page-key test uses `metrics.page`; new screenshot `density-compact.png`, `font-20.png`; update the project note "density changes bar/foot/padding, not row height". |
| T6   | Footer: fill, action hints right (derived from the selected row's `hint` + static `Actions`/`Esc` until the engine supplies them), toast glyph, count slot in the bar.                                                 | `ui/doc.rs`, `ui/theme.rs`; `Snapshot` gains `foot_hints`, `count`                                                   | ui tests: hints per view (list/prompt/detail/empty); toast replaces status; count shows only when rows > window. Screenshot `root` footer no longer empty.                                                                   |
| T7   | Empty, loading (150 ms delay + skeleton rows), error row look.                                                                                                                                                         | `ui/list.rs`, `ui/doc.rs`, `ui/theme.rs`; delay flag from `app.rs` (existing timer thread, no new wake while hidden) | ui tests: empty block text; skeleton only after the delay flag; `perf_toggle_and_idle_rss` wakeups 0; screenshots `loading`, new `empty.png`, `error.png`.                                                                   |
| T8   | Prompt + full detail view restyle (step counter in the bar, choice rows, detail typography, key/value table for `md` tables).                                                                                          | `ui/prompt.rs`, `ui/detail.rs`, `ui/theme.rs`                                                                        | existing prompt/detail snapshot tests; screenshots `preview`, new `prompt.png`.                                                                                                                                              |
| T9   | Editor look: paddings, 22 px rows, max text column, dim markers, current line, thumb colour, find bar, footer content (position, words, save state, hints).                                                            | `ui/edit_css.rs`, `ui/edit_doc.rs`, `ui/editor.rs`; `editor_host.rs` only to expose ln/col/words                     | `perf_editor_760x520_at_2` budgets unchanged; edit_doc tests for footer text and marker spans; screenshot `editor`.                                                                                                          |
| T10  | Actions panel + split preview **visuals** behind the engine features of the round 4 plan (pooled nodes: 8 action rows, detail pane reused).                                                                            | `ui/doc.rs`, new `ui/actions.rs`, `ui/theme.rs`                                                                      | blocked on the round 4 plan for model fields; ui tests with a hand-built `UiModel`; list perf re-run with the panel open; screenshots `actions.png`, `split.png` match the mockups.                                          |
| T11  | Docs: `crates/magic-palette/AGENTS.md` (tokens, metrics), README screenshots, project notes; mark this plan done per task.                                                                                             | docs only                                                                                                            | `pnpm format:check`.                                                                                                                                                                                                         |

Status: T0 - T11 done (branch `claude/vibrant-archimedes-759v36`; T10 by palette-7 lane B2, see its
"Lane B result"). Deviations: the footer ends with `Close`/`Back Esc`, then `#fsep` + `Actions Ctrl
K` (T10); prompt choices have no
number keycaps (no key behaviour yet); page keys still move 50 rows (engine-owned, not
`metrics.page`); empty state comes from the engine's no-matches note (`Row.note`) and the bar count
from `UiModel.first/total` (both added before the palette-7 field freeze); no `error.png` (the mock
has no failure switch); editor find bar has no keycaps, code/quote fills span the 84-column text,
"unsaved" = text not yet sent to the plugin. Perf after T2 - T9: list @2 p95 4.75 ms; presented
key → commit p95 5.3 - 7.4 ms (baseline 4.6 - 5.8; one run in nine had a 15.8 ms outlier over the
8 ms budget).

Order: T0 → T1 → T2 → T3 → T4 → T5 → T6 → T7; T8, T9 in parallel after T3 (different files); T10
after the round 4 plan. Each task is one PR-sized commit set; T2 and T6 change `doc.rs` skeleton:
do not run them in parallel.

Perf guard for T2 - T7: per-row node count grows from 8 to at most 12 (bar span, tile, 2 keycaps);
50 pooled rows → ≤ 200 extra nodes. If `list` p95 at @2 rises above 6 ms, drop the keycap
nodes for non-selected rows from the pool (keep one shared hint node set).

## 5. Open points / unverified

T0 spike result (pinned Blitz 0.3.0-beta.6, vello_cpu; scratch test with one PNG per feature,
not merged): `text-overflow: ellipsis` is **not** painted (identical to clip: fallback = clip,
as today); `letter-spacing` works; `border-radius` on a flex child works; an absolutely positioned
child (the selection bar) and `::before` with `content:''` both paint (implementation uses a real
`<span class="bar">`: no pseudo-element in the pool); an absolutely positioned overlay over the
list with an alpha fill (`#rrggbbaa`) works; `min()` and `calc()` of custom properties work.

- Mockups were rendered with Chromium + Inter; Blitz output will differ (T0 decides fallbacks).
- Whether the pinned Blitz supports `text-overflow`, `letter-spacing` and absolutely positioned
  overlays is not checked in this round.
- A real icon set (bundled subset font, named icons in the manifest) is deliberately out: it
  needs a manifest field (round 4 plan) and a binary-size check (`perf_binary_size`).
- The derived-colour table in 2.3 is from a script, 5 % mix steps; exact hex values may move by
  one step in the Rust port.
- Findings are read from the committed `docs/screenshots/*.png`; this plan changes none of them.

## Round 2: kaihuman look

The original kaihuman palette (`kaihuman-hq/kaihuman`, `packages/palette/src/command-palette.ts`
`STYLES`, `apps/desktop-palette/braindump.html`) read calmer than round 1. Study: the original CSS
rendered verbatim in Chromium at 2x next to `docs/screenshots/`.

Differences found (original → round 1): monospace 13 px, one weight, hierarchy by colour and size
→ sans 15 px, three weights; square 1 px `#2a2a2a` edge → radius 12; full-bleed `#171717` fill +
2 px full-height mint bar → inset blue rect + half-height bar; one sparing accent (`#7dd3a7`) →
blue on caret, chip, tile, bar, fill; text-only rows (title + 11 px subtitle) → a monogram tile on
every row; uppercase tracked crumb → grey prefix chip; muted one-line footer → tinted bar with
bold labels.

Done:

- Theme `kaihuman` (`EXTRA` beside the cascivo `PALETTES`, `palette_core::theme::EXTRA_THEMES`) is
  the default and the `auto` dark side: `0d0d0d 111111 1c1c1c 2a2a2a 333333 f5f5f5 8a8a8a 7dd3a7
  0d0d0d 7dd3a7 e5c07b e06c75 61afef 7dd3a7 171717`, monospace 13, radius 0. Every text pair is
  AA (the original's `#6b6b6b` placeholder, 3.65:1, became muted `#8a8a8a`).
- `look = flat | card` (`[theme.overrides] look`; card for the 12 cascivo themes, flat for
  kaihuman): flat = full-bleed rows, 2 px full-height bar, no icon tiles, crumb chip as uppercase
  tracked accent text + `›`, left-aligned empty state, border-only keycaps. Values are CSS
  variables plus one appended rule block, so the rule set stays one.
- All themes: tone dot element, quieter footer labels, monogram ≤ 2 chars, the chip shows the
  mode title, the prompt step no longer repeats its text in the footer, hover fill never brighter
  than the selection, bar/footer height follow the font size at half rate (kaihuman: bar 52,
  footer 30, row 38, 9 rows).
- Beyond the copy: crumb inline in the bar (no extra row), keycaps kept (scan faster than prose,
  the mono font may lack `⏎`), status in the footer (the original's status line cost 27 px).
- Not possible in Blitz: scrim, drop shadow and backdrop blur (the layer surface is exactly the
  panel), `::before` content (a real `.dot` element instead).
- Screenshots regenerated (`theme-dark.png` added for the round-1 default).
