//! Mode `q`: knowledge captures. Each one becomes its own `.kh/raw/<epoch>-<slug>.md` file, as
//! `kaihuman capture`, the console's Quick knowledge page and the extension's clippings write
//! them, so `/kb-ingest` picks it up with the rest. Written create-only (no `sha`).
//!
//! Port of REF `palette/knowledge.ts` + `captureItems` (`actions.ts`) and the backend's
//! `capture_knowledge`. A submitted query (Enter in `q`) writes and answers one item that opens
//! the new file; typing alone writes nothing. Unprefixed text (`main`) is offered as
//! `capture:text:<text>`, written by its default action.

use palette_core::proto::Item;

use crate::gh::paths::{console_file_url, is_knowledge_path};
use crate::plugin::{Act, Cx, KMode, Query, Req, item_id};

const MODE: &str = "capture";
pub const KNOWLEDGE_INBOX: &str = ".kh/raw";

/// `[^a-z0-9]+` → `-`, trimmed, lowercase, ≤ 40, no trailing `-`, else `note`.
fn slug_of(line: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in line.chars() {
        if c.is_ascii_alphanumeric() {
            if gap && !out.is_empty() {
                out.push('-');
            }
            gap = false;
            out.push(c.to_ascii_lowercase());
        } else {
            gap = true;
        }
    }
    out.truncate(40);
    let slug = out.trim_end_matches('-');
    if slug.is_empty() {
        "note".into()
    } else {
        slug.into()
    }
}

/// The file for `text`: its first non-empty line is the title and names the file, the whole text
/// is the body. Fails on blank text, so nothing empty reaches the inbox.
pub fn knowledge_note(text: &str, now_ms: i64) -> Result<(String, String), String> {
    let body = text.trim();
    if body.is_empty() {
        return Err("Nothing to capture".into());
    }
    let first = body.split('\n').next().unwrap_or("").trim();
    let title: String = first
        .chars()
        .take(80)
        .collect::<String>()
        .replace('"', "\\\"");
    let date = jiff::Timestamp::from_millisecond(now_ms)
        .map_err(|e| e.to_string())?
        .strftime("%Y-%m-%d")
        .to_string();
    Ok((
        format!("{KNOWLEDGE_INBOX}/{now_ms}-{}.md", slug_of(first)),
        format!(
            "---\ntitle: \"{title}\"\nurl: ''\ndate: {date}\nprocessed: false\ntags: [general]\n---\n\n{body}\n"
        ),
    ))
}

fn first_line(text: &str) -> &str {
    text.trim().split('\n').next().unwrap_or("")
}

/// Writes the capture create-only; answers its path and console link.
fn save(cx: &Cx, text: &str) -> Result<(String, String), String> {
    let (path, content) = knowledge_note(text, cx.now_ms() as i64)?;
    if !is_knowledge_path(&path) {
        return Err(format!("Refusing to write {path}"));
    }
    let gh = cx.gh()?;
    gh.write(
        &path,
        &content,
        None,
        "Capture knowledge via the desktop palette",
    )?;
    let url = console_file_url(&path, gh.repo());
    Ok((path, url))
}

pub struct Capture;

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Capture)
}

impl KMode for Capture {
    fn query(&self, cx: &Cx, req: &Req, q: &Query) -> Result<(), String> {
        if q.submit {
            let (path, url) = save(cx, &q.text)?;
            let mut item = Item::new(
                item_id(MODE, &path),
                format!("Captured “{}”", first_line(&q.text)),
            );
            item.subtitle = Some(format!("{path} · ⏎ opens it in Kaihuman"));
            item.url = Some(url);
            req.items(vec![item], false);
        } else if q.main && !q.text.trim().is_empty() {
            let item = Item::new(
                item_id(MODE, &format!("text:{}", q.text)),
                format!("Capture “{}”", first_line(&q.text)),
            );
            req.items(vec![item], false);
        } else {
            req.items(Vec::new(), false);
        }
        Ok(())
    }

    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        let text = act
            .item
            .as_deref()
            .and_then(|i| i.strip_prefix("text:"))
            .ok_or_else(|| format!("unknown action {}", act.action))?;
        save(cx, text)?;
        req.done(Some(format!("Captured “{}”", first_line(text))));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_follow_the_first_line() {
        for (line, want) in [
            ("Hello, World!", "hello-world"),
            ("  --a__b--  ", "a-b"),
            ("!!!", "note"),
            ("Ünï", "n"),
            ("", "note"),
            (
                &"abcdefghij ".repeat(5),
                "abcdefghij-abcdefghij-abcdefghij-abcdefg",
            ),
            (
                "abcdefghi jklmnopqrstuvwxyz abcdefghijk lmn",
                "abcdefghi-jklmnopqrstuvwxyz-abcdefghijk",
            ),
        ] {
            assert_eq!(slug_of(line), want, "{line:?}");
        }
        assert_eq!(slug_of(&"a".repeat(60)).len(), 40);
    }

    #[test]
    fn a_note_has_frontmatter_title_and_body() {
        let (path, content) =
            knowledge_note("  A \"quote\"\nsecond line \n", 1_700_000_000_000).unwrap();
        assert_eq!(path, ".kh/raw/1700000000000-a-quote.md");
        assert_eq!(
            content,
            "---\ntitle: \"A \\\"quote\\\"\"\nurl: ''\ndate: 2023-11-14\nprocessed: false\ntags: [general]\n---\n\nA \"quote\"\nsecond line\n"
        );
        assert!(is_knowledge_path(&path));
        assert_eq!(knowledge_note(" \n ", 0).unwrap_err(), "Nothing to capture");
    }

    #[test]
    fn long_titles_are_cut_at_80() {
        let (_, content) = knowledge_note(&"x".repeat(100), 0).unwrap();
        assert!(content.contains(&format!("title: \"{}\"\n", "x".repeat(80))));
    }
}
