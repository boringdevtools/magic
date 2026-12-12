//! Line-level highlighting ("markdown-ish"): headings, list markers, quotes, fenced code; fence
//! state cached per line, rescanned from the edited line until it stops changing. Owner: E1.4.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Syntax {
    #[default]
    Plain,
    Markdown,
}

/// One class per row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum LineKind {
    #[default]
    Plain,
    H1,
    H2,
    H3,
    List,
    Quote,
    /// A ```` ``` ```` fence line.
    Fence,
    /// Inside a fenced block.
    Code,
}
