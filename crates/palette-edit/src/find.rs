//! Find: case-insensitive substring unless the query has an uppercase letter; matches of the
//! visible rows, count, next/prev; accept selects the current match. Owner: E1.4.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindCmd {
    /// Ctrl+F: open the bar (prefilled with the selection, if one line).
    Open,
    /// The query changed.
    Query(String),
    Next,
    Prev,
    /// Esc/Enter in the bar: close it, select the current match.
    Accept,
    /// Close without moving the caret.
    Close,
}

/// What the host shows in the find bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FindBar {
    pub query: String,
    /// Matches in the whole text.
    pub count: usize,
    /// 0-based index of the current match.
    pub current: Option<usize>,
}
