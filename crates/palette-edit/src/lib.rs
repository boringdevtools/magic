//! palette-edit: the pure editing core of the palette's built-in editor (plan
//! `docs/plans/palette-editor-plan.md` section 2.1). Line buffer, cursor and selection, undo,
//! soft wrap by display cells, find, line-level syntax, and a [`Frame`] of the visible rows.
//! No UI, no protocol types: hosts map their keys through [`keys`] and draw [`Frame`]s.
//!
//! Module list and the public types are frozen (contract C3); bodies belong to E1.1-E1.4.

pub mod buffer;
pub mod editor;
pub mod find;
pub mod frame;
pub mod keys;
pub mod motion;
pub mod pos;
pub mod syntax;
pub mod undo;
pub mod view;
pub mod word;
pub mod wrap;

pub use buffer::{Buffer, Edit};
pub use editor::{Changed, Cmd, Editor, Motion, Options, Outcome};
pub use find::{FindBar, FindCmd};
pub use frame::{Frame, FrameRow, SpanKind};
pub use pos::{Pos, Sel};
pub use syntax::{LineKind, Syntax};

/// Longest text the editor holds (bytes). Half the protocol's 1 MiB line limit, so a JSON-escaped
/// `editor` message with this text still fits.
pub const MAX_TEXT: usize = 512 << 10;
/// Display cells of a tab.
pub const TAB_CELLS: usize = 4;

#[cfg(test)]
mod tests {
    use super::*;

    /// The frozen surface compiles and the stubs do not panic.
    #[test]
    fn skeleton_surface() {
        let mut e = Editor::new("", Options::default());
        let out = e.command(Cmd::Insert("x".into()), 0);
        let _: (Changed, Option<String>) = (out.changed, out.clipboard);
        let f: Frame = e.frame();
        assert!(f.rows.len() <= Options::default().rows);
        e.set_options(Options::default());
        e.mark_saved();
        assert!(!e.is_dirty());
        assert_eq!(e.selected_text(), "");
        let _ = keys::command("ctrl+z");
        let _ = Buffer::from_text("a\r\nb").apply(Edit::insert(Pos::default(), "x"));
    }
}
