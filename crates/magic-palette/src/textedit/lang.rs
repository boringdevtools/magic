//! What a file is: prose or code, the colours of its words, how it writes comments.

use std::path::Path;

use palette_edit::{Buffer, Editor, Frame, SpanKind, TAB_CELLS};
use vv::hl::{Cache, Lang, Tok};

use crate::ui::edit_doc::RowToks;

/// Longer texts and lines stay in one colour.
const MAX_TEXT: usize = 1 << 20;
const MAX_LINE: usize = 2000;

fn ext(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Prose is a centred column with Markdown; everything else gets the whole width and line numbers.
pub fn prose(path: Option<&Path>) -> bool {
    let Some(p) = path else { return true };
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    match ext(p).as_str() {
        "md" | "markdown" | "mdx" | "txt" | "text" | "org" | "rst" | "adoc" | "eml" => true,
        "" => [
            "README",
            "LICENSE",
            "TODO",
            "NOTES",
            "COMMIT_EDITMSG",
            "MERGE_MSG",
            "TAG_EDITMSG",
        ]
        .contains(&&*name),
        _ => false,
    }
}

/// The language with colours, by name or by a `#!` line.
pub fn code(path: Option<&Path>, first: &str) -> Option<Lang> {
    let p = path?;
    Lang::from_path(p).or_else(|| Lang::from_first_line(first))
}

/// How lines are commented: `(before, after)`.
pub fn comment(path: Option<&Path>, code: Option<&Code>) -> (&'static str, &'static str) {
    match code.map(|c| c.cache.lang()) {
        Some(Lang::Ts | Lang::Js | Lang::Rust | Lang::Json) => return ("//", ""),
        Some(Lang::Css) => return ("/*", "*/"),
        Some(Lang::Html) => return ("<!--", "-->"),
        Some(Lang::Bash | Lang::Toml | Lang::Yaml) => return ("#", ""),
        None => {}
    }
    match path.map(ext).unwrap_or_default().as_str() {
        "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "go" | "java" | "kt" | "swift" | "dart"
        | "php" | "scss" | "zig" => ("//", ""),
        "lua" | "sql" | "hs" => ("--", ""),
        _ if prose(path) => ("<!--", "-->"),
        "xml" | "svg" | "vue" | "svelte" => ("<!--", "-->"),
        _ => ("#", ""),
    }
}

fn class(t: Tok) -> &'static str {
    match t {
        Tok::Plain => "",
        Tok::Keyword | Tok::Tag => "tk",
        Tok::Type | Tok::Func | Tok::Key => "ty",
        Tok::String => "ts",
        Tok::Number | Tok::Attr | Tok::Const => "tn",
        Tok::Comment => "tc",
        Tok::Punct => "tp",
    }
}

/// Colours of one text, kept in step with its edits.
pub struct Code {
    cache: Cache,
    /// The lines the cache knows, and the revision they are from.
    lines: Vec<String>,
    rev: Option<u64>,
    off: bool,
}

impl Code {
    pub fn new(lang: Lang) -> Code {
        Code {
            cache: Cache::new(lang),
            lines: vec![],
            rev: None,
            off: false,
        }
    }

    pub fn name(&self) -> &'static str {
        match self.cache.lang() {
            Lang::Ts => "TypeScript",
            Lang::Js => "JavaScript",
            Lang::Html => "HTML",
            Lang::Css => "CSS",
            Lang::Rust => "Rust",
            Lang::Bash => "Shell",
            Lang::Json => "JSON",
            Lang::Toml => "TOML",
            Lang::Yaml => "YAML",
        }
    }

    /// Follow the buffer: only the lines between the first and the last changed one are new.
    pub fn sync(&mut self, buf: &Buffer) {
        if self.rev == Some(buf.rev()) {
            return;
        }
        self.off = buf.len_bytes() > MAX_TEXT;
        if self.off {
            return;
        }
        let new = buf.lines();
        let same = |a: &(&String, &String)| a.0 == a.1;
        let head = self.lines.iter().zip(new).take_while(same).count();
        let most = self.lines.len().min(new.len()) - head;
        let tail = (self.lines.iter().rev().zip(new.iter().rev()))
            .take(most)
            .take_while(same)
            .count();
        let (removed, added) = (self.lines.len() - tail - head, &new[head..new.len() - tail]);
        if self.rev.is_some() {
            self.cache.splice(head, removed, added.len());
        }
        self.lines
            .splice(head..head + removed, added.iter().cloned());
        self.cache.sync(new.len(), |i| &new[i]);
        self.rev = Some(buf.rev());
    }

    /// Colours of the visible rows, as ranges of each row's text.
    pub fn rows(&self, ed: &mut Editor, frame: &Frame) -> Vec<RowToks> {
        if self.off {
            return vec![];
        }
        (frame.rows.iter().enumerate())
            .map(|(i, row)| {
                let (from, to) = (ed.row_start(i), ed.row_end(i));
                let line = ed.buffer().line(row.line);
                let writing = row.spans.iter().any(|s| s.0 == SpanKind::Preedit);
                if writing || line.len() > MAX_LINE {
                    return vec![];
                }
                // A tab is drawn as spaces.
                let drawn = |col: usize| {
                    let t = &line[from..col];
                    t.len() + t.matches('\t').count() * (TAB_CELLS - 1)
                };
                (self.cache.spans(row.line, line).iter())
                    .filter(|s| s.end > from && s.start < to)
                    .map(|s| (drawn(s.start.max(from))..drawn(s.end.min(to)), class(s.tok)))
                    .collect()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_edit::{Cmd, Motion, Options};

    #[test]
    fn kinds_of_files() {
        let cases: &[(&str, bool, Option<Lang>, &str)] = &[
            ("a.md", true, None, "<!--"),
            ("README", true, None, "<!--"),
            ("a.RS", false, Some(Lang::Rust), "//"),
            ("a.py", false, None, "#"),
            ("a.go", false, None, "//"),
            ("Makefile", false, None, "#"),
            ("a.svg", false, None, "<!--"),
            (".zshrc", false, Some(Lang::Bash), "#"),
        ];
        for (name, is_prose, lang, com) in cases {
            let p = Some(Path::new(name));
            let c = code(p, "");
            assert_eq!((prose(p), c), (*is_prose, *lang), "{name}");
            assert_eq!(comment(p, c.map(Code::new).as_ref()).0, *com, "{name}");
        }
        assert!(prose(None));
        assert_eq!(code(Some(Path::new("run")), "#!/bin/sh"), Some(Lang::Bash));
    }

    /// The colours after edits are those of the same text opened fresh.
    #[test]
    fn colours_follow_edits() {
        let opts = Options {
            cols: 12,
            rows: 20,
            ..Options::default()
        };
        let text = "fn a() {\n\tlet x = \"a long string here\";\n}\n// done\n";
        let mut ed = Editor::new(text, opts);
        let mut c = Code::new(Lang::Rust);
        let look = |c: &mut Code, ed: &mut Editor| {
            let f = ed.frame();
            c.sync(ed.buffer());
            let r = c.rows(ed, &f);
            for (row, toks) in f.rows.iter().zip(&r) {
                let t: String = row.spans.iter().map(|s| s.1.as_str()).collect();
                for (r, _) in toks {
                    assert!(t.get(r.clone()).is_some(), "{t:?} {r:?}");
                }
            }
            r
        };
        let r = look(&mut c, &mut ed);
        assert!(r[0].contains(&(0..2, "tk")), "{:?}", r[0]);
        assert!(r[1].contains(&(4..7, "tk")), "after the tab: {:?}", r[1]);
        let steps = [
            Cmd::Insert("/* ".into()),
            Cmd::Move(Motion::DocEnd, false),
            Cmd::Insert("let y = 1;\n*/ let z = 2;".into()),
            Cmd::Undo,
            Cmd::Undo,
            Cmd::SelectAll,
            Cmd::Backspace,
            Cmd::Undo,
        ];
        for s in steps {
            ed.command(s.clone(), 0);
            let got = look(&mut c, &mut ed);
            let mut fresh = Editor::new(&ed.text(), opts);
            fresh.set_sel(ed.sel());
            assert_eq!(
                got.iter().flatten().count(),
                look(&mut Code::new(Lang::Rust), &mut fresh)
                    .iter()
                    .flatten()
                    .count(),
                "{s:?}"
            );
        }
    }
}
