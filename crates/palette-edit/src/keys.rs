//! Default key table: key strings as `palette_core::model::PaletteKey` prints them
//! (`ctrl+z`, `shift+left`, `ctrl+shift+end`) → [`Cmd`]. Hosts check plugin-declared keys
//! first. Owner: E1.4.

use crate::editor::{Cmd, Motion};
use crate::find::FindCmd;

/// The editor command for `key`, if the table has one (`None`: not an editor key; paste and
/// close are the host's).
pub fn command(key: &str) -> Option<Cmd> {
    let lower = key.to_ascii_lowercase();
    let (mut ctrl, mut alt, mut shift, mut logo) = (false, false, false, false);
    let mut name = "";
    for part in lower.split('+') {
        match part {
            "ctrl" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            "super" => logo = true,
            p => name = p,
        }
    }
    if alt || logo || name.is_empty() {
        return None;
    }
    let mv = |m| Some(Cmd::Move(m, shift));
    match (ctrl, name) {
        (false, "left") => mv(Motion::Left),
        (false, "right") => mv(Motion::Right),
        (false, "up") => mv(Motion::Up),
        (false, "down") => mv(Motion::Down),
        (false, "home") => mv(Motion::Home),
        (false, "end") => mv(Motion::End),
        (false, "pageup") => mv(Motion::PageUp),
        (false, "pagedown") => mv(Motion::PageDown),
        (true, "left") => mv(Motion::WordLeft),
        (true, "right") => mv(Motion::WordRight),
        (true, "home") => mv(Motion::DocStart),
        (true, "end") => mv(Motion::DocEnd),
        (false, "backspace") if !shift => Some(Cmd::Backspace),
        (false, "delete") if !shift => Some(Cmd::Delete),
        (true, "backspace") if !shift => Some(Cmd::DeleteWordBack),
        (true, "delete") if !shift => Some(Cmd::DeleteWordFwd),
        (false, "enter" | "return") if !shift => Some(Cmd::Newline),
        (false, "tab") => Some(if shift { Cmd::Outdent } else { Cmd::Indent }),
        (true, "a") if !shift => Some(Cmd::SelectAll),
        (true, "z") => Some(if shift { Cmd::Redo } else { Cmd::Undo }),
        (true, "y") if !shift => Some(Cmd::Redo),
        (true, "c") if !shift => Some(Cmd::Copy),
        (true, "x") if !shift => Some(Cmd::Cut),
        (true, "f") if !shift => Some(Cmd::Find(FindCmd::Open)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_table() {
        let cases: &[(&str, Option<Cmd>)] = &[
            ("left", Some(Cmd::Move(Motion::Left, false))),
            ("shift+left", Some(Cmd::Move(Motion::Left, true))),
            ("ctrl+shift+end", Some(Cmd::Move(Motion::DocEnd, true))),
            ("ctrl+left", Some(Cmd::Move(Motion::WordLeft, false))),
            ("ctrl+backspace", Some(Cmd::DeleteWordBack)),
            ("shift+tab", Some(Cmd::Outdent)),
            ("tab", Some(Cmd::Indent)),
            ("ctrl+z", Some(Cmd::Undo)),
            ("ctrl+shift+z", Some(Cmd::Redo)),
            ("ctrl+y", Some(Cmd::Redo)),
            ("Ctrl+F", Some(Cmd::Find(FindCmd::Open))),
            ("shift+ctrl+a", None),
            ("ctrl+s", None),
            ("ctrl+v", None),
            ("esc", None),
            ("alt+left", None),
            ("", None),
        ];
        for (k, want) in cases {
            assert_eq!(command(k), *want, "{k}");
        }
    }
}
