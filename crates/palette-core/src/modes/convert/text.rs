//! Convert: letter case (`>k` only, for text nothing else reads) and Lorem ipsum.

use super::item;
use crate::proto::Item;

/// `fooBar`, `foo_bar`, `Foo bar` -> `["foo", "bar"]`; `parseHTMLString` -> parse, html, string.
fn words(text: &str) -> Vec<String> {
    let c: Vec<char> = text.chars().collect();
    // `([a-z0-9])([A-Z])` -> "$1 $2"
    let mut a = Vec::with_capacity(c.len() + 4);
    for (i, ch) in c.iter().enumerate() {
        a.push(*ch);
        if (ch.is_ascii_lowercase() || ch.is_ascii_digit())
            && c.get(i + 1).is_some_and(char::is_ascii_uppercase)
        {
            a.push(' ');
        }
    }
    // `([A-Z]+)([A-Z][a-z])` -> "$1 $2": a run of 2+ capitals before a lowercase letter splits
    // before its last capital.
    let mut b = Vec::with_capacity(a.len() + 4);
    let mut i = 0;
    while i < a.len() {
        if a[i].is_ascii_uppercase() {
            let s = i;
            while i < a.len() && a[i].is_ascii_uppercase() {
                i += 1;
            }
            let n = i - s;
            if n >= 2 && a.get(i).is_some_and(char::is_ascii_lowercase) {
                b.extend(&a[s..i - 1]);
                b.push(' ');
                b.push(a[i - 1]);
            } else {
                b.extend(&a[s..i]);
            }
        } else {
            b.push(a[i]);
            i += 1;
        }
    }
    b.into_iter()
        .collect::<String>()
        .split(|c: char| c.is_whitespace() || "_-./".contains(c))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn capitalized(w: &str) -> String {
    let mut c = w.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

pub(super) fn case_items(text: &str) -> Vec<Item> {
    let list = words(text);
    if list.is_empty() || !text.chars().any(|c| c.is_alphabetic() && !c.is_numeric()) {
        return Vec::new();
    }
    let camel: String = list
        .iter()
        .enumerate()
        .map(|(i, w)| if i > 0 { capitalized(w) } else { w.clone() })
        .collect();
    let pascal: String = list.iter().map(|w| capitalized(w)).collect();
    let title: Vec<String> = list.iter().map(|w| capitalized(w)).collect();
    let cases = [
        ("camelCase", camel),
        ("PascalCase", pascal),
        ("snake_case", list.join("_")),
        ("kebab-case", list.join("-")),
        ("CONSTANT_CASE", list.join("_").to_uppercase()),
        ("Title Case", title.join(" ")),
        ("Sentence case", capitalized(&list.join(" "))),
        ("lower case", text.to_lowercase()),
        ("UPPER CASE", text.to_uppercase()),
    ];
    cases
        .into_iter()
        .map(|(name, v)| item(&format!("case:{name}"), v, name.to_string()))
        .collect()
}

const LOREM: [&str; 4] = [
    "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.",
    "Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat.",
    "Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur.",
    "Excepteur sint occaecat cupidatat non proident, sunt in culpa qui officia deserunt mollit anim id est laborum.",
];

fn paragraph(index: usize) -> String {
    (0..LOREM.len())
        .map(|at| LOREM[(at + index) % LOREM.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

/// `lorem` or `lorem 5`: a sentence, a paragraph and that many paragraphs (3 by default).
pub(super) fn lorem_items(text: &str) -> Vec<Item> {
    let lower = text.to_lowercase();
    let Some(rest) = lower.strip_prefix("lorem") else {
        return Vec::new();
    };
    let count = if rest.is_empty() {
        3
    } else if rest.starts_with(char::is_whitespace)
        && !rest.trim().is_empty()
        && rest.trim().len() <= 2
        && rest.trim().chars().all(|c| c.is_ascii_digit())
    {
        rest.trim().parse::<usize>().unwrap_or(3).max(1)
    } else {
        return Vec::new();
    };
    let paragraphs: Vec<String> = (0..count).map(paragraph).collect();
    vec![
        item(
            "lorem:sentence",
            LOREM[0].to_string(),
            "One sentence".into(),
        ),
        item("lorem:paragraph", paragraph(0), "One paragraph".into()),
        item(
            "lorem:paragraphs",
            paragraphs.join("\n\n"),
            format!("{count} paragraphs"),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::convert::{conversion_items, tests::values};

    #[test]
    fn every_case_only_when_asked_for_everything() {
        assert!(values("user profile ID", false).is_empty());
        assert_eq!(
            values("user profileId", true),
            [
                "userProfileId",
                "UserProfileId",
                "user_profile_id",
                "user-profile-id",
                "USER_PROFILE_ID",
                "User Profile Id",
                "User profile id",
                "user profileid",
                "USER PROFILEID",
            ]
        );
    }

    #[test]
    fn acronyms_are_one_word() {
        assert_eq!(values("parseHTMLString", true)[2], "parse_html_string");
        assert_eq!(values("ABc", true)[2], "a_bc");
        assert_eq!(values("foo.bar/baz-qux", true)[2], "foo_bar_baz_qux");
    }

    #[test]
    fn needs_a_letter() {
        assert!(case_items("123 456").is_empty());
        assert!(case_items("___").is_empty());
    }

    #[test]
    fn filler_text_on_lorem() {
        let items = conversion_items("lorem 2", true);
        let subs: Vec<_> = items.iter().map(|i| i.subtitle.clone().unwrap()).collect();
        assert_eq!(subs, ["One sentence", "One paragraph", "2 paragraphs"]);
        assert_eq!(items[2].copy.as_ref().unwrap().split("\n\n").count(), 2);
        assert!(
            items[0]
                .copy
                .as_ref()
                .unwrap()
                .starts_with("Lorem ipsum dolor sit amet")
        );
        let d = conversion_items("LOREM", true);
        assert_eq!(d[2].subtitle.as_deref(), Some("3 paragraphs"));
        assert_eq!(
            conversion_items("lorem 0", true)[2].subtitle.as_deref(),
            Some("1 paragraphs")
        );
        assert!(conversion_items("lorem", false).is_empty());
        assert!(lorem_items("lorem 123").is_empty());
        assert!(lorem_items("lorem x").is_empty());
        // paragraph 1 starts with the second sentence
        assert!(paragraph(1).starts_with("Ut enim"));
    }
}
