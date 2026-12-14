//! Engine: `?` help rows. REF `helpItems` / `helpTopics`: the prefixes (Enter switches), what
//! searching and the keys do, then the actions (Enter runs one). Built from what is registered,
//! so it never lists what is not there.

use super::recents::LIMIT;

pub const SECTION_PREFIXES: &str = "Prefixes — ⏎ switches to one";
pub const SECTION_TOPICS: &str = "Searching and keys";
pub const SECTION_ACTIONS: &str = "Actions — ⏎ runs one";

/// What the help says about searching and keys. `engines` = names of the web search engines.
pub fn topics(engines: &[&str]) -> Vec<(String, String)> {
    let web = if engines.is_empty() {
        "No search engines — add some in palette.toml".to_string()
    } else {
        format!(
            "Anything typed is offered to {} — ⏎ with nothing else matching searches the first",
            engines.join(", ")
        )
    };
    [
        (
            "Type to search",
            "Recent items first, then what the modes offer, actions below them".to_string(),
        ),
        ("Search the web", web),
        (
            "↑ ↓  ⏎",
            "Move through the list and choose; the list wraps".to_string(),
        ),
        (
            "⇥ or →",
            "Open the entries under the selected one — a repository’s pages, say".to_string(),
        ),
        (
            "Esc",
            "Back one step: a field, a list, a mode — then close the palette".to_string(),
        ),
        (
            "Backspace on an empty input",
            "Leaves the current mode and gives its prefix back".to_string(),
        ),
        (
            "Recent in a mode",
            format!(
                "Each prefix lists the last {LIMIT} entries you chose in it first, while nothing is typed"
            ),
        ),
        (
            "Alt+1 … Alt+9",
            "Choose row 1 to 9 of what is shown; in a choice a plain digit picks".to_string(),
        ),
        (
            "Alt+P",
            "Pin or unpin the selected entry — pins lead the list while nothing is typed"
                .to_string(),
        ),
    ]
    .into_iter()
    .map(|(t, s)| (t.to_string(), s))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_help_topics() {
        let t = topics(&["Google", "DuckDuckGo"]);
        assert_eq!(t.len(), 9);
        assert!(t[1].1.contains("Google, DuckDuckGo"));
        assert!(topics(&[])[1].1.starts_with("No search engines"));
        assert!(t[6].1.contains("last 10"));
    }
}
