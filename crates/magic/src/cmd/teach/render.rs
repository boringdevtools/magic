//! The page (plan "Rendering rules"). Pure.

use super::types::{Kind, Merged, Meta, Section};

/// `false` for `commands` on an API doc and `endpoints` on a CLI doc (caller exits 2).
pub fn section_allowed(_kind: Kind, _section: Section) -> bool {
    true
}

/// Header + all sections, or header + one section.
pub fn render(_m: &Merged, _meta: &Meta, _section: Option<Section>) -> String {
    String::new()
}
