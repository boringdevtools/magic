//! Engine: pins and number keys (plan palette-7 U11). Pins live in the usage store
//! ([`super::frecency::Usage::pins`]) and lead the empty root list; Alt+1..9 chooses row n of
//! the visible list (any list); [`PIN_KEY`] pins / unpins the selected item (the action panel
//! of lane B offers the same through [`crate::engine::state::Engine::toggle_pin`]).

use crate::model::{Key, PaletteKey};

/// Pin / unpin the selected item.
pub const PIN_KEY: &str = "alt+p";
/// Host action id of "Reset ranking" (the action panel lists it at the root; lane B).
pub const RESET_RANKING: &str = "host.reset_ranking";

/// Alt+1..9 → row 0..8 of the visible list.
pub fn alt_digit(k: PaletteKey) -> Option<usize> {
    let m = k.mods;
    if !m.alt || m.ctrl || m.logo {
        return None;
    }
    match k.key {
        Key::Char(c @ '1'..='9') => Some(c as usize - '1' as usize),
        _ => None,
    }
}

/// A plain digit 1..9 typed into a choice step: choice 0..8.
pub fn plain_digit(text: &str, choices: usize) -> Option<usize> {
    let mut cs = text.chars();
    let (Some(c @ '1'..='9'), None) = (cs.next(), cs.next()) else {
        return None;
    };
    let n = c as usize - '1' as usize;
    (n < choices).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits() {
        assert_eq!(alt_digit("alt+1".parse().unwrap()), Some(0));
        assert_eq!(alt_digit("alt+9".parse().unwrap()), Some(8));
        assert_eq!(alt_digit("alt+0".parse().unwrap()), None);
        assert_eq!(alt_digit("ctrl+alt+1".parse().unwrap()), None);
        assert_eq!(alt_digit("ctrl+1".parse().unwrap()), None);
        assert_eq!(plain_digit("2", 3), Some(1));
        assert_eq!(plain_digit("4", 3), None);
        assert_eq!(plain_digit("12", 20), None);
        assert_eq!(plain_digit("a", 3), None);
    }
}
