//! Quick notes (`kh note`, the console's /quick-note): `- YYYY-MM-DD text` lines, newest first,
//! in `<app>/dump.md`. Owner: C1.

use super::files::app_folder;
use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::store::Store;

fn dump_path(store: &dyn Store) -> Result<String, KhError> {
    Ok(format!("{}/dump.md", app_folder(&store.tree()?)))
}

/// One line of the note file.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Note {
    pub kind: &'static str,
    pub path: String,
    /// 1-based.
    pub line: usize,
    pub date: Option<String>,
    pub text: String,
}

/// The text on one line (newlines become spaces); empty = usage error.
fn one_line(text: &str) -> Result<String, KhError> {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return Err(KhError::Usage("the note is empty".into()));
    }
    Ok(t)
}

pub fn add(cx: &Ctx, text: &str) -> Result<Outcome, KhError> {
    let text = one_line(text)?;
    let path = dump_path(cx.store)?;
    let date = cx.today().to_string();
    let line = format!("- {date} {text}\n");
    let shown: String = text.chars().take(50).collect();
    let c = cx.store.edit(
        &path,
        &cx.message(format!("note: add \"{shown}\"")),
        &|old| {
            let old = std::str::from_utf8(old.unwrap_or_default())
                .map_err(|_| KhError::Invalid(format!("{path} is not UTF-8 text")))?;
            Ok(format!("{line}{old}").into_bytes())
        },
    )?;
    Ok(Outcome::new("note.add")
        .committed(&c)
        .path(&path)
        .with("date", date)
        .with("text", text))
}

fn parse_line(path: &str, n: usize, raw: &str) -> Option<Note> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    let body = t.strip_prefix("- ").unwrap_or(t);
    let (date, text) = match body.split_once(' ') {
        Some((d, rest)) if is_date(d) => (Some(d.to_string()), rest.trim()),
        _ if is_date(body) => (Some(body.to_string()), ""),
        _ => (None, body),
    };
    Some(Note {
        kind: "note",
        path: path.to_string(),
        line: n,
        date,
        text: text.to_string(),
    })
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

/// The notes, newest first (file order); a missing file is empty.
pub fn list(store: &dyn Store, limit: usize) -> Result<Vec<Note>, KhError> {
    let path = dump_path(store)?;
    let Some(file) = store.read(&path)? else {
        return Ok(vec![]);
    };
    Ok(file
        .text()?
        .lines()
        .enumerate()
        .filter_map(|(i, l)| parse_line(&path, i + 1, l))
        .take(limit)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::mem::MemStore;

    #[test]
    fn add_prepends_and_list_parses() {
        let s = MemStore::new();
        let cx = Ctx::new(&s, "2026-03-04T10:00:00+00:00[UTC]".parse().unwrap());
        add(&cx, "first\nthing").unwrap();
        add(&cx, "second").unwrap();
        assert_eq!(
            s.text(".kh/dump.md").unwrap(),
            "- 2026-03-04 second\n- 2026-03-04 first thing\n"
        );
        let l = list(&s, 10).unwrap();
        assert_eq!((l[1].line, l[1].text.as_str()), (2, "first thing"));
        assert_eq!(list(&s, 1).unwrap().len(), 1);
        assert_eq!(add(&cx, " \n").unwrap_err().code(), "usage");
        assert_eq!(parse_line("p", 1, "free text").unwrap().date, None);
    }
}
