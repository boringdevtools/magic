//! Default key table: key strings as `palette_core::model::PaletteKey` prints them
//! (`ctrl+z`, `shift+left`, `ctrl+shift+end`) → [`Cmd`]. Hosts check plugin-declared keys
//! first. Owner: E1.4.

use crate::editor::Cmd;

/// The editor command for `key`, if the table has one (`None`: not an editor key).
pub fn command(key: &str) -> Option<Cmd> {
    let _ = key;
    None
}
