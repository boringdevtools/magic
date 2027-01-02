//! The formats of a copy: what the watcher takes from `text/uri-list`, and what an old entry
//! gives back to the program it is pasted into.

use std::path::{Path, PathBuf};

use palette_core::fx::clip::Parts;

use super::store::{self, Entry};

pub const HTML: &str = "text/html";
pub const URIS: &str = "text/uri-list";
/// GNOME's programs and most other file managers; the first line says `copy` or `cut`.
const GNOME: &str = "x-special/gnome-copied-files";
const TEXTS: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "TEXT",
    "STRING",
];

/// The files a `text/uri-list` names; `None` if it names anything else, such as a web page.
pub fn paths_of(list: &str) -> Option<Vec<String>> {
    let lines = list.lines().map(str::trim);
    let all: Option<Vec<String>> = lines
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(path_of)
        .collect();
    all.filter(|a| !a.is_empty())
}

fn path_of(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let raw = &rest.as_bytes()[rest.find('/')?..];
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = raw.get(i + 1..i + 3).filter(|_| raw[i] == b'%');
        let hex = hex.and_then(|h| std::str::from_utf8(h).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(raw[i]);
                i += 1;
            }
        }
    }
    // One path per line in the store.
    String::from_utf8(out).ok().filter(|p| !p.contains('\n'))
}

/// Everything `e` can be pasted as; `None` = it is only text (or a picture).
pub fn parts(file: &Path, e: &Entry) -> Option<Parts> {
    let mut parts: Parts = Vec::new();
    if e.files {
        let uris: Vec<String> = e.text.lines().map(|p| uri(&PathBuf::from(p))).collect();
        // Always `copy`, also for files that were cut: an old entry must not move anything.
        parts.push((GNOME.into(), format!("copy\n{}", uris.join("\n")).into()));
        parts.push((URIS.into(), (uris.join("\r\n") + "\r\n").into()));
    } else {
        let html = store::html_path(file, e.html.as_ref()?);
        parts.push((HTML.into(), std::fs::read(html).ok()?));
    }
    for t in TEXTS {
        parts.push((t.into(), e.text.clone().into()));
    }
    Some(parts)
}

/// `file://` URL of an absolute path, bytes outside `A-Za-z0-9/._~-` percent-encoded.
pub fn uri(p: &Path) -> String {
    let mut u = String::from("file://");
    for b in p.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/._~-".contains(&b) {
            u.push(b as char);
        } else {
            u.push_str(&format!("%{b:02X}"));
        }
    }
    u
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::store::Store;

    #[test]
    fn files_from_a_uri_list() {
        let list = "# a comment\r\nfile:///home/a%20b/%C3%BC.png\r\nfile://localhost/c%\r\n";
        assert_eq!(paths_of(list).unwrap(), ["/home/a b/ü.png", "/c%"]);
        for other in [
            "",
            "https://example.com",
            "file:///a\nhttps://b.c",
            "file:///a%0Ab",
            "file:///%FF",
        ] {
            assert_eq!(paths_of(other), None, "{other}");
        }
    }

    #[test]
    fn parts_of_files_and_formatted_text() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("c.json");
        let files = ["/a b".to_string(), "/c".to_string()];
        Store::record_files(&f, &files, 1, 9, 7).unwrap();
        Store::record_html(&f, "hi", b"<b>hi</b>", 2, 9, 7).unwrap();
        Store::record(&f, "plain", 3, 9, 7).unwrap();
        let s = Store::load(&f);
        let all = |i: usize| parts(&f, &s.entries[i]);
        let get = |p: &Parts, m: &str| {
            let v = &p.iter().find(|p| p.0 == m).unwrap().1;
            String::from_utf8(v.clone()).unwrap()
        };
        assert!(all(0).is_none());
        let html = all(1).unwrap();
        assert_eq!(get(&html, HTML), "<b>hi</b>");
        assert_eq!(get(&html, "text/plain"), "hi");
        let files = all(2).unwrap();
        assert_eq!(get(&files, GNOME), "copy\nfile:///a%20b\nfile:///c");
        assert_eq!(get(&files, URIS), "file:///a%20b\r\nfile:///c\r\n");
        assert_eq!(get(&files, "UTF8_STRING"), "/a b\n/c");
        assert_eq!(paths_of(&get(&files, URIS)).unwrap(), ["/a b", "/c"]);
    }
}
