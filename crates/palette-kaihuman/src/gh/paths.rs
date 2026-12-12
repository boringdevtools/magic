//! Console deep links and the write allowlists: the only repo paths the plugin writes.
//!
//! Port of REF `github.rs` (`encode_path`, `console_file_url`, `with_lines`), `requests.rs`
//! (`is_note_path`, `is_knowledge_path`), `entries.rs`, `ideas.rs`, `business.rs`.

/// The kaihuman console, where a repo file is opened rather than on GitHub.
pub const CONSOLE_URL: &str = "https://app.kaihuman.com";

/// What `encodeURIComponent` leaves alone.
fn keep(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b)
}

/// `encodeURIComponent` of one string.
pub fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if keep(b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `a b/c#1.md` → `a%20b/c%231.md`: each segment encoded, the slashes kept.
pub fn encode_path(path: &str) -> String {
    path.split('/')
        .map(encode_component)
        .collect::<Vec<_>>()
        .join("/")
}

/// `application/x-www-form-urlencoded` value (space = `+`), as `url::form_urlencoded`.
pub fn form_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b' ' => out.push('+'),
            b if b.is_ascii_alphanumeric() || b"*-._".contains(&b) => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Deep link that opens a repo file in the console.
pub fn console_file_url(path: &str, repo: &str) -> String {
    format!(
        "{CONSOLE_URL}/files/{}?repo={}",
        encode_path(path),
        form_encode(repo)
    )
}

/// New lines go at the top or bottom, a blank line away from what is there.
pub fn with_lines(current: &str, lines: &str, at_top: bool) -> String {
    match (current.is_empty(), at_top) {
        (true, _) => lines.to_string(),
        (false, true) => format!("{lines}\n\n{current}"),
        (false, false) => format!("{current}\n\n{lines}"),
    }
}

/// Notes are written inside the repo, never to a path that climbs out of it.
pub fn is_note_path(path: &str) -> bool {
    !path.starts_with('/') && path.split('/').all(|part| !part.is_empty() && part != "..")
}

/// A capture's own file, directly in the knowledge base's inbox (`.kh/raw/<name>.md`).
pub fn is_knowledge_path(path: &str) -> bool {
    path.strip_prefix(".kh/raw/")
        .and_then(|name| name.strip_suffix(".md"))
        .is_some_and(|name| {
            name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

/// Mirrors `ENTRY_SUFFIXES` in REF `palette/entries.ts`.
pub const ENTRY_SUFFIXES: [&str; 5] = [
    ".todos.md",
    ".actionlog.md",
    ".events.csv",
    ".prompts.md",
    ".commands.md",
];

/// A file of a kind `f` adds to, inside the repository.
pub fn is_entry_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    ENTRY_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix))
        && !path.starts_with('/')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// The ideas folder.
pub const IDEAS_FOLDER: &str = ".kh/ideas";

/// `.kh/ideas/<slug>.md`, slug of 2-40 `[a-z0-9-]`, not starting with `-`.
pub fn is_idea_path(path: &str) -> bool {
    path.strip_prefix(".kh/ideas/")
        .and_then(|name| name.strip_suffix(".md"))
        .is_some_and(|slug| {
            (2..=40).contains(&slug.len())
                && slug.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
                && slug
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

const BUSINESS_ROOT: &str = ".kh/business";

/// `asSlug`: `^[a-z0-9][a-z0-9-]{1,39}$`.
fn is_slug(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=40).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn business_parts(path: &str) -> Option<Vec<&str>> {
    Some(
        path.strip_prefix(BUSINESS_ROOT)?
            .strip_prefix('/')?
            .split('/')
            .collect(),
    )
}

/// The one file a business capture writes (`isCaptureWritePath`).
pub fn is_capture_write_path(path: &str) -> bool {
    match business_parts(path).as_deref() {
        Some(["clients", client, "todos.todos.md" | "log.actionlog.md"]) => is_slug(client),
        Some(["time", "running.yaml"]) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_files_to_the_console_encoded_like_the_extension() {
        assert_eq!(
            console_file_url("notes/a b#1.md", "o/r"),
            "https://app.kaihuman.com/files/notes/a%20b%231.md?repo=o%2Fr"
        );
        assert_eq!(encode_path("ä/(x)!~*'.md"), "%C3%A4/(x)!~*'.md");
        assert_eq!(form_encode("a b&c"), "a+b%26c");
    }

    #[test]
    fn places_new_lines_a_blank_line_away() {
        assert_eq!(with_lines("", "- new", true), "- new");
        assert_eq!(with_lines("- old", "- new", true), "- new\n\n- old");
        assert_eq!(with_lines("- old", "- new", false), "- old\n\n- new");
    }

    #[test]
    fn writes_notes_only_inside_the_repo() {
        assert!(is_note_path(".lifeos/dump.md"));
        assert!(is_note_path("log.actionlog.md"));
        for bad in ["/etc/x.md", "../x.md", "a/../../x.md", "a//b.md", ""] {
            assert!(!is_note_path(bad), "{bad} should be refused");
        }
    }

    #[test]
    fn captures_knowledge_only_into_the_inbox() {
        assert!(is_knowledge_path(".kh/raw/1758700000000-a-thought.md"));
        for bad in [
            ".kh/raw/processed/1-a.md",
            ".kh/raw/../x.md",
            ".kh/wiki/1-a.md",
            ".kh/raw/1-a.txt",
            "/.kh/raw/1-a.md",
            ".kh/raw/.md",
            ".kh/raw/-a.md",
        ] {
            assert!(!is_knowledge_path(bad), "{bad} should be refused");
        }
    }

    #[test]
    fn entry_paths_are_the_known_kinds_inside_the_repo() {
        for ok in [
            "a.todos.md",
            "x/Log.ActionLog.md",
            "e.events.csv",
            "p/q.prompts.md",
            "c.commands.md",
        ] {
            assert!(is_entry_path(ok), "{ok}");
        }
        for bad in [
            "README.md",
            "/a.todos.md",
            "../a.todos.md",
            "a/./b.todos.md",
            "a//b.todos.md",
        ] {
            assert!(!is_entry_path(bad), "{bad}");
        }
    }

    #[test]
    fn ideas_only_directly_in_the_folder() {
        assert!(is_idea_path(".kh/ideas/ab.md"));
        assert!(is_idea_path(".kh/ideas/1-new-thing.md"));
        for bad in [
            "README.md",
            ".kh/ideas/../x.md",
            ".kh/ideas/sub/ab.md",
            ".kh/ideas/a.md",
            ".kh/ideas/-ab.md",
            ".kh/ideas/AB.md",
        ] {
            assert!(!is_idea_path(bad), "{bad}");
        }
        assert!(!is_idea_path(&format!(".kh/ideas/{}.md", "a".repeat(41))));
    }

    #[test]
    fn business_capture_writes_only_its_files() {
        for ok in [
            ".kh/business/clients/acme/todos.todos.md",
            ".kh/business/clients/acme/log.actionlog.md",
            ".kh/business/time/running.yaml",
        ] {
            assert!(is_capture_write_path(ok), "{ok}");
        }
        for bad in [
            ".kh/business/business.yaml",
            ".kh/business/clients/a/todos.todos.md",
            ".kh/business/clients/../todos.todos.md",
            ".kh/business/clients/acme/client.yaml",
            ".kh/businessx/time/running.yaml",
            "clients/acme/todos.todos.md",
        ] {
            assert!(!is_capture_write_path(bad), "{bad}");
        }
    }
}
