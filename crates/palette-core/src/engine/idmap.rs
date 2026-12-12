//! Mode id aliases: ids that moved (plan palette-7 lane 0 task 4). Old ids in recents, `open <id>`
//! and mock scripts keep working: `Recents::load` renames stored ids, `Engine::open_mode` (and the
//! `open` command) map the old id.

use super::recents::Recent;

/// `(old id, new id)`.
pub const ALIASES: &[(&str, &str)] = &[("kaihuman.usage", "usage")];

/// The current id for `id` (itself when it never moved).
pub fn canonical(id: &str) -> &str {
    ALIASES
        .iter()
        .find(|(old, _)| *old == id)
        .map_or(id, |(_, new)| new)
}

/// Rewrite a stored recent's mode; `true` when it changed (the caller saves).
pub fn rewrite_recent(r: &mut Recent) -> bool {
    let new = canonical(&r.mode);
    if new == r.mode {
        return false;
    }
    r.mode = new.to_string();
    true
}

/// `open <id>` (or a bare id) with an old id rewritten.
pub fn rewrite_open(text: &str) -> String {
    match text.split_once(' ') {
        Some(("open", id)) => format!("open {}", canonical(id.trim())),
        None => canonical(text).to_string(),
        Some(_) => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idmap_rewrites_recents_and_open() {
        let mut r = Recent {
            mode: "kaihuman.usage".into(),
            title: "Usage".into(),
            ..Recent::default()
        };
        assert!(rewrite_recent(&mut r));
        assert_eq!(r.mode, "usage");
        assert!(!rewrite_recent(&mut r));
        assert_eq!(rewrite_open("open kaihuman.usage"), "open usage");
        assert_eq!(rewrite_open("kaihuman.usage"), "usage");
        assert_eq!(rewrite_open("open kaihuman.ideas"), "open kaihuman.ideas");
        assert_eq!(canonical("files"), "files");
    }
}
