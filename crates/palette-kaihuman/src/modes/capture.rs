//! Mode `q`: knowledge captures. Each one becomes its own `.kh/raw/<epoch>-<slug>.md` file, as
//! `kaihuman capture`, the console's Quick knowledge page and the extension's clippings write
//! them, so `/kb-ingest` picks it up with the rest. Written create-only (no `sha`).
//!
//! Port of REF `palette/knowledge.ts` + `captureItems` (`actions.ts`) and the backend's
//! `capture_knowledge`. A submitted query (Enter in `q`) writes and answers one item that opens
//! the new file; typing alone writes nothing. Unprefixed text (`main`) is offered as
//! `capture:text:<text>`, written by its default action.

use palette_core::proto::Item;

use crate::error::KhError;
use crate::gh::paths::{console_file_url, is_knowledge_path};
use crate::plugin::{Act, Cx, KMode, Query, Req, item_id};

const MODE: &str = "capture";

fn first_line(text: &str) -> &str {
    text.trim().split('\n').next().unwrap_or("")
}

/// Writes the capture create-only (`kh kb add`); answers its path and console link.
fn save(cx: &Cx, text: &str) -> Result<(String, String), String> {
    let out = super::run_op(cx, |o| {
        let blank = |e| match e {
            // The one message the palette always gave for blank text.
            KhError::Usage(_) => KhError::Usage("Nothing to capture".into()),
            e => e,
        };
        let planned = crate::ops::kb::add_path(o, None, text, &[]).map_err(blank)?;
        if !is_knowledge_path(&planned) {
            return Err(KhError::Invalid(format!("Refusing to write {planned}")));
        }
        crate::ops::kb::add(o, None, text, &[]).map_err(blank)
    })?;
    let path = out.path.ok_or("the capture has no path")?;
    let url = console_file_url(&path, cx.gh()?.repo());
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
    use crate::ops::Ctx as OpCtx;
    use crate::store::mem::MemStore;

    fn capture(text: &str, now_ms: i64) -> Result<(String, String), KhError> {
        let s = MemStore::new();
        let now = jiff::Timestamp::from_millisecond(now_ms)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC);
        let out = crate::ops::kb::add(&OpCtx::new(&s, now), None, text, &[])?;
        let path = out.path.unwrap();
        Ok((path.clone(), s.text(&path).unwrap()))
    }

    /// The bytes the palette wrote before `kh kb add` took over.
    #[test]
    fn a_note_has_frontmatter_title_and_body() {
        let (path, content) = capture("  A \"quote\"\nsecond line \n", 1_700_000_000_000).unwrap();
        assert_eq!(path, ".kh/raw/1700000000000-a-quote.md");
        assert_eq!(
            content,
            "---\ntitle: \"A \\\"quote\\\"\"\nurl: ''\ndate: 2023-11-14\nprocessed: false\ntags: [general]\n---\n\nA \"quote\"\nsecond line\n"
        );
        assert!(is_knowledge_path(&path));
        assert!(matches!(capture(" \n ", 0), Err(KhError::Usage(_))));
    }

    #[test]
    fn slugs_follow_the_first_line() {
        for (line, want) in [
            ("Hello, World!", "hello-world"),
            ("!!!", "note"),
            ("Ünï", "n"),
            (
                &"abcdefghij ".repeat(5),
                "abcdefghij-abcdefghij-abcdefghij-abcdefg",
            ),
        ] {
            let (path, _) = capture(line, 5).unwrap();
            assert_eq!(path, format!(".kh/raw/5-{want}.md"), "{line:?}");
        }
    }

    #[test]
    fn long_titles_are_cut_at_80() {
        let (_, content) = capture(&"x".repeat(100), 0).unwrap();
        assert!(content.contains(&format!("title: \"{}\"\n", "x".repeat(80))));
    }
}
