# palette-9: parity gaps (magic side)

Compared with the original kaihuman palette (`kaihuman-hq/kaihuman` `packages/palette/src`,
`apps/desktop-palette`), its inventory (`palette-0-kaihuman-inventory.md`) and kaihuman's
`doc/palette-parity-report.md` (2026-12-14). Only host / UI / keys / base modes count here: the
kaihuman modes live in the external `kh` plugin. Out of scope (other lanes): plugin install CLI,
`>u` setup, file content search, ee/eee modes, the look (themes lane).

Already at parity (checked, not gaps): Esc / Backspace-at-empty / Tab / Right / Left chains,
wrapping Up/Down, PageUp/PageDown, `>l` vs `>le` shadowing, "space enters" hint, offer rows,
mode recents (10), global recents filtered by the text, `Loading…`, row click, wifi / calc /
files / translate behaviour, default engines / assistants / tools, `?` topics, paste. No hide on
focus loss in either palette (the original closes on backdrop click and Esc).

| id | gap | decision |
| --- | --- | --- |
| P0 | App launches should order the root apps list (empty and filtered) by frecency, then name | already so: `a_chosen` records every launch path, `a_bonus` orders inside a rank tier; locked by `launched_app_leads_root_apps_empty_and_filtered` (engine) and `mock_launched_app_leads_the_empty_root` (daemon + `usage.json`). `query` keeps ignoring usage (decided in lane A: deterministic output) |
| G0 | `query --plugins=all` dropped plugins' `ready.contribute` (report M3/P19: contributed `l` `e` tools missing from `?` and routing) | implemented: plugins start at once, `ready` lines are awaited ≤ 2 s and merged like the daemon does |
| G1 | Input editing thinner than the original `<input>`: no Ctrl+Left/Right word moves, no Ctrl+Delete; no selection (Shift+arrows, Ctrl+A, replace-on-type after a prompt step back), no click-to-place caret | implemented: Ctrl+Left/Right, Ctrl+Delete. Skip selection and mouse caret: needs a selection model and drawn highlight in the Blitz input for little gain in one-line queries |
| G2 | Link tools (`>l >e >m >n >i`) lose their recent queries (original lists typed terms as "Recent") | implemented: the term opened through a tool is a per-tool recent, listed under "Recent" while the tool's input is empty |
| G3 | wifi and Claude usage moved chosen rows into "Recent", breaking their fixed order (original `recents: false`) | implemented: `recents: false` on both |
| G4 | Submit modes (`>t`, `>o`) with typed, unsubmitted text show an empty list and no hint that Enter is needed (original `⏎ translate`) | implemented: note row `⏎ <mode title>` |
| G5 | Choosing a translate history row only fills the input; a second Enter is needed (original submits at once) | implemented: `set_query` from the open submit mode submits the text |
| G6 | Translate history rows have no "Recent" heading and no subtitle (original "⏎ translate again") | implemented |
| G7 | `?` help shows the one-line placeholder, not a longer description, and long rows are cut | skip: needs a new `ModeMeta`/manifest field and wrapped rows; the placeholders are improved instead (G10) |
| G8 | Engines, assistants, tools, `[alias]`, `[prefix]`, `[fallback]` load once; the original re-read settings on every show | implemented: the `palette.toml` watcher's `reload` re-applies them (link lists + lane A config). `[[quicklink]]` still needs a restart (web mode reads once) |
| G9 | The empty root footer no longer lists the prefixes (`? help · >b >p >t …`) | skip: the footer holds row hints and `Actions Ctrl K`; `?`, root "Commands" rows and pins cover discovery |
| G10 | Shorter mode placeholders (wifi, files) than the original | implemented: original wording ("⏎ connects", "c: contents too, a: the whole disk") |

Unverified: everything on a real compositor (keys come from the engine tests and the mock).
