//! Undo/redo: inverse edits + cursor, coalesced per word and within 1 s (injected clock); paste,
//! cut, newline are own groups; cap 1000 groups / 8 MiB; redo cleared on edit. Owner: E1.2.

use crate::buffer::Edit;
use crate::pos::Sel;

pub const MAX_GROUPS: usize = 1000;
pub const MAX_BYTES: usize = 8 << 20;
const COALESCE_MS: u64 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One typed grapheme; `ws` = it is whitespace.
    Typing {
        ws: bool,
    },
    Back,
    Del,
    /// Own group, never coalesced.
    Other,
}

#[derive(Debug, Clone)]
pub struct Group {
    /// Inverse edits in the order they were made; revert applies them last to first.
    pub edits: Vec<Edit>,
    pub before: Sel,
    pub after: Sel,
    kind: Kind,
    last_ms: u64,
    bytes: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Undo {
    pub undo: Vec<Group>,
    pub redo: Vec<Group>,
    bytes: usize,
    /// Open [`Undo::begin_group`] calls.
    depth: usize,
    /// Selection when the outermost group opened.
    group_before: Sel,
    /// The open group has its entry on `undo`.
    grouped: bool,
}

impl Undo {
    /// Until the matching [`Undo::end_group`] all edits join one group. Nests.
    pub(crate) fn begin_group(&mut self, before: Sel) {
        if self.depth == 0 {
            self.group_before = before;
            self.grouped = false;
        }
        self.depth += 1;
    }

    /// Close one level; the outermost one ends the group with the caret at `after`.
    pub(crate) fn end_group(&mut self, after: Sel) {
        let Some(depth) = self.depth.checked_sub(1) else {
            return;
        };
        self.depth = depth;
        if depth == 0 && std::mem::take(&mut self.grouped) {
            if let Some(g) = self.undo.last_mut() {
                g.after = after;
            }
            self.seal();
        }
    }

    pub(crate) fn in_group(&self) -> bool {
        self.depth > 0
    }

    /// Start recording an edit: continue the last group when it coalesces, else open a new one.
    pub fn begin(&mut self, mut kind: Kind, mut before: Sel, now: u64) {
        if self.depth > 0 {
            if self.grouped {
                return;
            }
            (kind, before) = (Kind::Other, self.group_before);
        }
        let cont = match (self.undo.last(), kind) {
            (Some(g), _) if before.is_empty() && g.after == before => {
                now.saturating_sub(g.last_ms) <= COALESCE_MS
                    && match (g.kind, kind) {
                        (Kind::Typing { ws: pws }, Kind::Typing { ws }) => !(pws && !ws),
                        (Kind::Back, Kind::Back) | (Kind::Del, Kind::Del) => true,
                        _ => false,
                    }
            }
            _ => false,
        };
        self.grouped = self.depth > 0;
        if !cont {
            self.undo.push(Group {
                edits: Vec::new(),
                before,
                after: before,
                kind,
                last_ms: now,
                bytes: 0,
            });
        } else if let Some(g) = self.undo.last_mut() {
            g.kind = kind;
        }
    }

    /// Add an inverse edit to the open group; clears redo.
    pub fn push(&mut self, inv: Edit) {
        self.redo.clear();
        if let Some(g) = self.undo.last_mut() {
            let n = inv.text.len() + 64;
            g.bytes += n;
            self.bytes += n;
            g.edits.push(inv);
        }
    }

    /// Close the group with the caret after the edit; enforce the caps.
    pub fn end(&mut self, after: Sel, now: u64) {
        if self.undo.last().is_some_and(|g| g.edits.is_empty()) {
            self.undo.pop();
            self.grouped = false;
        } else if let Some(g) = self.undo.last_mut() {
            g.after = after;
            g.last_ms = now;
        }
        while self.undo.len() > MAX_GROUPS || (self.bytes > MAX_BYTES && self.undo.len() > 1) {
            self.bytes -= self.undo.remove(0).bytes;
        }
    }

    /// Nothing after this coalesces into the last group.
    pub fn seal(&mut self) {
        if let Some(g) = self.undo.last_mut() {
            g.kind = Kind::Other;
        }
    }

    pub fn pop_undo(&mut self) -> Option<Group> {
        let g = self.undo.pop()?;
        self.bytes -= g.bytes;
        Some(g)
    }

    pub fn push_undo(&mut self, g: Group) {
        self.bytes += g.bytes;
        self.undo.push(g);
    }

    /// A group made by reverting `of` (`edits` = what the revert returned, in apply order).
    pub fn reverted(of: &Group, edits: Vec<Edit>) -> Group {
        let bytes = edits.iter().map(|e| e.text.len() + 64).sum();
        Group {
            edits,
            before: of.after,
            after: of.before,
            kind: Kind::Other,
            last_ms: 0,
            bytes,
        }
    }
}
