//! Built-in editor host (palette-editor-plan 2.2): owns a `palette_edit::Editor`, routes keys
//! (plugin-declared → `editor.key`, else the editor table), debounces `changed` (400 ms,
//! injected clock), tracks `rev`/`base_rev`, writes the recovery file. Pure: no shell.
//! Owner: E4.1 (S4).
