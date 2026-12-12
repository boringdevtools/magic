//! Layer shell: xkb keysym + modifiers → [`PaletteKey`], typed text, or paste.
//!
//! Pure (no Wayland objects): `layer_input.rs` feeds it SCTK `KeyEvent`s. Blitz `Ctx` has no
//! modifiers (plan section 9), so the shell resolves them here.
//! Owner: T1.5 (docs/plans/palette-3-plan.md).

use palette_core::model::{Key, Mods, PaletteKey};
use smithay_client_toolkit::seat::keyboard::Keysym;

/// What one key press means to the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mapped {
    Key(PaletteKey),
    /// Text to insert (plain or shifted printable keys).
    Text(String),
    /// Ctrl+V / Shift+Insert: the shell reads the clipboard and sends it as text.
    Paste,
}

fn named(sym: Keysym) -> Option<Key> {
    Some(match sym {
        Keysym::Escape => Key::Escape,
        Keysym::Return | Keysym::KP_Enter | Keysym::ISO_Enter => Key::Enter,
        Keysym::Tab | Keysym::ISO_Left_Tab | Keysym::KP_Tab => Key::Tab,
        Keysym::BackSpace => Key::Backspace,
        Keysym::Delete | Keysym::KP_Delete => Key::Delete,
        Keysym::Left | Keysym::KP_Left => Key::Left,
        Keysym::Right | Keysym::KP_Right => Key::Right,
        Keysym::Up | Keysym::KP_Up => Key::Up,
        Keysym::Down | Keysym::KP_Down => Key::Down,
        Keysym::Home | Keysym::KP_Home => Key::Home,
        Keysym::End | Keysym::KP_End => Key::End,
        Keysym::Prior | Keysym::KP_Prior => Key::PageUp,
        Keysym::Next | Keysym::KP_Next => Key::PageDown,
        _ => return None,
    })
}

/// Map one key press. `utf8` is xkb's text for the press (control chars for Ctrl+letter).
/// Modifier-only and unknown keys give `None`.
pub fn map(sym: Keysym, mods: Mods, utf8: Option<&str>) -> Option<Mapped> {
    let cmd = mods.ctrl || mods.alt || mods.logo;
    if (mods.ctrl && !mods.alt && !mods.logo && matches!(sym, Keysym::v | Keysym::V))
        || (mods.shift && !cmd && sym == Keysym::Insert)
    {
        return Some(Mapped::Paste);
    }
    if let Some(key) = named(sym) {
        // ISO_Left_Tab is what xkb sends for Shift+Tab; keep the shift.
        let mut mods = mods;
        if sym == Keysym::ISO_Left_Tab {
            mods.shift = true;
        }
        return Some(Mapped::Key(PaletteKey { key, mods }));
    }
    if cmd {
        let c = sym.key_char().filter(|c| !c.is_control())?;
        let lower = c.to_lowercase().next().unwrap_or(c);
        return Some(Mapped::Key(PaletteKey {
            key: Key::Char(lower),
            mods,
        }));
    }
    let text = utf8.filter(|t| !t.is_empty() && !t.chars().any(char::is_control))?;
    Some(Mapped::Text(text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(ctrl: bool, alt: bool, shift: bool, logo: bool) -> Mods {
        Mods {
            ctrl,
            alt,
            shift,
            logo,
        }
    }

    fn key(s: &str) -> Option<Mapped> {
        Some(Mapped::Key(s.parse().unwrap()))
    }

    fn text(s: &str) -> Option<Mapped> {
        Some(Mapped::Text(s.into()))
    }

    #[test]
    fn table() {
        let none = Mods::default();
        let ctrl = m(true, false, false, false);
        let shift = m(false, false, true, false);
        let alt = m(false, true, false, false);
        let cs = m(true, false, true, false);
        type Case<'a> = (Keysym, Mods, Option<&'a str>, Option<Mapped>);
        let cases: &[Case] = &[
            (Keysym::Escape, none, Some("\u{1b}"), key("esc")),
            (Keysym::Return, none, Some("\r"), key("enter")),
            (Keysym::KP_Enter, none, Some("\r"), key("enter")),
            (Keysym::Return, ctrl, Some("\r"), key("ctrl+enter")),
            (Keysym::Return, shift, Some("\r"), key("shift+enter")),
            (Keysym::Tab, none, Some("\t"), key("tab")),
            (Keysym::ISO_Left_Tab, none, None, key("shift+tab")),
            (Keysym::BackSpace, none, Some("\u{8}"), key("backspace")),
            (
                Keysym::BackSpace,
                ctrl,
                Some("\u{8}"),
                key("ctrl+backspace"),
            ),
            (Keysym::Delete, none, Some("\u{7f}"), key("delete")),
            (Keysym::Up, none, None, key("up")),
            (Keysym::KP_Down, none, None, key("down")),
            (Keysym::Left, none, None, key("left")),
            (Keysym::Right, none, None, key("right")),
            (Keysym::Home, none, None, key("home")),
            (Keysym::End, none, None, key("end")),
            (Keysym::Prior, none, None, key("pageup")),
            (Keysym::Next, none, None, key("pagedown")),
            (Keysym::s, ctrl, Some("\u{13}"), key("ctrl+s")),
            (Keysym::S, cs, Some("\u{13}"), key("ctrl+shift+s")),
            (Keysym::n, ctrl, Some("\u{e}"), key("ctrl+n")),
            (Keysym::m, alt, Some("m"), key("alt+m")),
            (Keysym::_1, ctrl, Some("1"), key("ctrl+1")),
            (Keysym::comma, ctrl, Some(","), key("ctrl+,")),
            (Keysym::v, ctrl, Some("\u{16}"), Some(Mapped::Paste)),
            (Keysym::Insert, shift, None, Some(Mapped::Paste)),
            (Keysym::Insert, none, None, None),
            (Keysym::a, none, Some("a"), text("a")),
            (Keysym::A, shift, Some("A"), text("A")),
            (Keysym::space, none, Some(" "), text(" ")),
            (Keysym::space, ctrl, Some(" "), key("ctrl+space")),
            (Keysym::question, shift, Some("?"), text("?")),
            (Keysym::adiaeresis, none, Some("ä"), text("ä")),
            (
                Keysym::EuroSign,
                m(false, false, false, false),
                Some("€"),
                text("€"),
            ),
            (Keysym::Shift_L, shift, None, None),
            (Keysym::Control_L, ctrl, None, None),
            (Keysym::F5, none, None, None),
            (Keysym::dead_acute, none, None, None),
        ];
        for (sym, mods, utf8, want) in cases {
            assert_eq!(&map(*sym, *mods, *utf8), want, "{sym:?} {mods:?} {utf8:?}");
        }
    }
}
