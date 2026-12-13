//! Engine: split preview state (plan palette-7 lane B1). Pure parts: the view, the settle delay,
//! the text cap. The request / answer glue is in `seam_b.rs`.

use std::time::Duration;

use crate::proto::{MAX_PREVIEW, PreviewFormat};

/// The selection must rest this long before a `preview` request goes out.
pub const SETTLE: Duration = Duration::from_millis(80);

/// The detail pane's content. `stale`: the selection moved on and the answer for the new item
/// has not arrived yet (the front end dims the old text).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PreviewView {
    /// Item id the text belongs to.
    pub item: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub format: PreviewFormat,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kv: Vec<(String, String)>,
    #[serde(default)]
    pub stale: bool,
}

/// `text` cut to at most [`MAX_PREVIEW`] bytes on a char boundary.
pub fn cut(mut text: String) -> String {
    if text.len() > MAX_PREVIEW {
        let mut end = MAX_PREVIEW;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_text_cut_at_64k() {
        assert_eq!(cut("abc".into()), "abc");
        let s = "é".repeat(MAX_PREVIEW); // 2 bytes each
        let c = cut(s);
        assert!(c.len() <= MAX_PREVIEW && c.len() >= MAX_PREVIEW - 1);
        assert!(c.chars().all(|ch| ch == 'é'));
    }
}
