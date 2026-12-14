//! Braindumps: texts typed in the desktop braindump window, one markdown file each under
//! `.kh/braindumps/<id>.md`. Port of REF `formats/braindumps.ts`. The file name is the creation
//! time in ms and never changes, so editing the first line renames nothing.

pub const BRAINDUMP_FOLDER: &str = ".kh/braindumps";

/// Digits only (1-20), so an id or path from a page or webview can never name a file outside
/// the folder.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BraindumpId(String);

impl BraindumpId {
    /// `Some` only for 1-20 ASCII digits.
    pub fn new(id: &str) -> Option<Self> {
        let ok = (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| Self(id.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub fn braindump_path(id: &BraindumpId) -> String {
    format!("{BRAINDUMP_FOLDER}/{}.md", id.as_str())
}

/// The id a braindump's file names, or `None` for any other path (subfolders included).
pub fn braindump_id_of(path: &str) -> Option<BraindumpId> {
    let name = path.strip_prefix(".kh/braindumps/")?.strip_suffix(".md")?;
    BraindumpId::new(name)
}

/// The creation time in ms. Twenty digits can exceed `u64`; that saturates (TS: a float).
pub fn braindump_created_at(id: &BraindumpId) -> u64 {
    id.as_str().parse().unwrap_or(u64::MAX)
}

const TITLE_LENGTH: usize = 60;

/// The first non-empty line without its heading marks, shortened to fit a list row. Lengths are
/// UTF-16 code units, as in the TS original.
pub fn braindump_title(text: &str) -> String {
    let line = text
        .split('\n')
        .map(|line| {
            let line = line.trim_start();
            let line = if line.starts_with('#') {
                line.trim_start_matches('#').trim_start()
            } else {
                line
            };
            line.trim()
        })
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if line.is_empty() {
        return "(blank)".to_string();
    }
    if line.encode_utf16().count() <= TITLE_LENGTH {
        return line.to_string();
    }
    let mut kept = String::new();
    let mut units = 0;
    for c in line.chars() {
        units += c.len_utf16();
        if units > TITLE_LENGTH - 1 {
            break;
        }
        kept.push(c);
    }
    format!("{kept}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_braindump_by_its_id_and_reads_the_id_back() {
        let path = braindump_path(&BraindumpId::new("1790000000000").unwrap());
        assert_eq!(path, ".kh/braindumps/1790000000000.md");
        assert_eq!(braindump_id_of(&path).unwrap().as_str(), "1790000000000");
    }

    #[test]
    fn reads_the_creation_time_from_the_id() {
        let id = braindump_id_of(".kh/braindumps/1790000000000.md").unwrap();
        assert_eq!(braindump_created_at(&id), 1_790_000_000_000);
    }

    #[test]
    fn refuses_every_other_path() {
        for path in [
            ".kh/braindumps/../dump.md",
            ".kh/braindumps/notes.md",
            ".kh/braindumps/123.txt",
            ".kh/braindumps/archive/123.md",
            ".kh/braindumps/123456789012345678901.md",
            ".kh/raw/123.md",
            "/.kh/braindumps/123.md",
            "x.kh/braindumps/123.md",
            ".kh/braindumps/123.md\n",
        ] {
            assert!(braindump_id_of(path).is_none(), "{path:?}");
        }
    }

    #[test]
    fn title_is_the_first_non_empty_line_trimmed() {
        assert_eq!(
            braindump_title("\n\n  call the bank  \nabout the card"),
            "call the bank"
        );
    }

    #[test]
    fn title_drops_markdown_heading_marks() {
        assert_eq!(braindump_title("## Release plan\n- one"), "Release plan");
        assert_eq!(braindump_title("#\n# Real title"), "Real title");
    }

    #[test]
    fn title_shortens_long_lines_to_60_characters() {
        let title = braindump_title(&"x".repeat(100));
        assert_eq!(title.chars().count(), 60);
        assert!(title.ends_with('…'));
        assert_eq!(braindump_title(&"y".repeat(60)), "y".repeat(60));
    }

    #[test]
    fn title_says_so_when_there_is_nothing_to_show() {
        assert_eq!(braindump_title(""), "(blank)");
        assert_eq!(braindump_title(" \n\t\n"), "(blank)");
    }
}
