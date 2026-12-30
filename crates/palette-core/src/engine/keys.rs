//! Engine: key → command. Typed text never arrives here (`Engine::insert`); a [`PaletteKey`] is a
//! non-text key or a shortcut. REF `onKeyDown`: Esc back, Up/Down wrap, Tab / Right-at-end
//! children, Backspace-on-empty leaves the mode, Enter chooses; Ctrl+S / Ctrl+Enter and other
//! modified keys go to the selected item's actions (`actions[].key`).

use crate::model::{Key, PaletteKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Back,
    Enter,
    /// Selection by rows, wrapping.
    Move(isize),
    /// Selection by pages, clamped.
    Page(isize),
    Tab,
    Left,
    Right,
    Backspace,
    /// Ctrl+Backspace: delete the word before the cursor.
    BackspaceWord,
    Delete,
    /// Ctrl+Delete: delete the word after the cursor.
    DeleteWord,
    /// Ctrl+Left / Ctrl+Right: to the start of this or the previous word / the end of the next.
    WordLeft,
    WordRight,
    Home,
    End,
    /// Shift+Enter: a new line where the text may have several, else a shortcut.
    NewLine(PaletteKey),
    /// A modified key (`ctrl+s`, `ctrl+enter`) for the selected item's actions.
    Shortcut(PaletteKey),
}

pub fn command(k: PaletteKey) -> Command {
    let m = k.mods;
    let plain = !m.ctrl && !m.alt && !m.logo;
    match k.key {
        Key::Escape => Command::Back,
        Key::Enter if plain && !m.shift => Command::Enter,
        Key::Enter if plain => Command::NewLine(k),
        Key::Up if plain => Command::Move(-1),
        Key::Down if plain => Command::Move(1),
        Key::Tab if plain && m.shift => Command::Move(-1),
        Key::Tab if plain => Command::Tab,
        Key::PageUp if plain => Command::Page(-1),
        Key::PageDown if plain => Command::Page(1),
        Key::Left if plain => Command::Left,
        Key::Left if m.ctrl && !m.alt && !m.logo && !m.shift => Command::WordLeft,
        Key::Right if m.ctrl && !m.alt && !m.logo && !m.shift => Command::WordRight,
        Key::Delete if m.ctrl && !m.alt && !m.logo && !m.shift => Command::DeleteWord,
        Key::Right if plain => Command::Right,
        Key::Backspace if m.ctrl && !m.alt => Command::BackspaceWord,
        Key::Backspace if plain => Command::Backspace,
        Key::Delete if plain => Command::Delete,
        Key::Home if plain => Command::Home,
        Key::End if plain => Command::End,
        _ => Command::Shortcut(k),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_keys_table() {
        let cases: &[(&str, Command)] = &[
            ("esc", Command::Back),
            ("enter", Command::Enter),
            ("up", Command::Move(-1)),
            ("down", Command::Move(1)),
            ("shift+tab", Command::Move(-1)),
            ("tab", Command::Tab),
            ("pagedown", Command::Page(1)),
            ("right", Command::Right),
            ("left", Command::Left),
            ("backspace", Command::Backspace),
            ("ctrl+backspace", Command::BackspaceWord),
            ("home", Command::Home),
            ("end", Command::End),
            ("delete", Command::Delete),
            ("ctrl+left", Command::WordLeft),
            ("ctrl+right", Command::WordRight),
            ("ctrl+delete", Command::DeleteWord),
        ];
        for (k, want) in cases {
            assert_eq!(command(k.parse().unwrap()), *want, "{k}");
        }
        for k in ["ctrl+s", "ctrl+enter", "alt+m", "ctrl+up"] {
            let pk: PaletteKey = k.parse().unwrap();
            assert_eq!(command(pk), Command::Shortcut(pk), "{k}");
        }
        let pk: PaletteKey = "shift+enter".parse().unwrap();
        assert_eq!(command(pk), Command::NewLine(pk));
    }
}
