//! `open_url`: xdg-open / open / rundll32.

use super::{FxResult, spawn_detached};

/// http, https or mailto only (the URL comes from remote files).
pub fn is_openable_url(u: &str) -> bool {
    let rest = ["https://", "http://"]
        .iter()
        .find_map(|p| u.strip_prefix(p));
    match rest {
        Some(r) => {
            !r.is_empty()
                && !r.starts_with('/')
                && !u.chars().any(|c| c.is_whitespace() || c.is_control())
        }
        None => u
            .strip_prefix("mailto:")
            .is_some_and(|r| !r.is_empty() && !u.chars().any(char::is_control)),
    }
}

pub fn opener_argv(os: &str, url: &str) -> Vec<String> {
    let v = |a: &[&str]| {
        a.iter()
            .map(|s| s.to_string())
            .chain([url.to_string()])
            .collect()
    };
    match os {
        "macos" => v(&["open"]),
        // Not `cmd /c start`: cmd would read `&`, `|` and `^` in the URL.
        "windows" => v(&["rundll32", "url.dll,FileProtocolHandler"]),
        _ => v(&["xdg-open"]),
    }
}

pub fn open_url(url: &str) -> FxResult<()> {
    if !is_openable_url(url) {
        return Err("refusing to open that URL".into());
    }
    spawn_detached(&opener_argv(std::env::consts::OS, url), None)
}

/// Open a local file with the default application (the caller picks the path; no URL check).
pub fn open_path(path: &std::path::Path) -> FxResult<()> {
    spawn_detached(
        &opener_argv(std::env::consts::OS, &path.to_string_lossy()),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_table() {
        for ok in [
            "https://a.test/x?q=1",
            "http://localhost:3000",
            "mailto:a@b.test",
        ] {
            assert!(is_openable_url(ok), "{ok}");
        }
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://",
            "https:///x",
            "https://a b",
            "mailto:",
            "ftp://x",
            "",
            "https://a\nb",
        ] {
            assert!(!is_openable_url(bad), "{bad:?}");
        }
        assert_eq!(opener_argv("linux", "https://x"), ["xdg-open", "https://x"]);
        assert_eq!(opener_argv("macos", "https://x"), ["open", "https://x"]);
        assert_eq!(
            opener_argv("windows", "u"),
            ["rundll32", "url.dll,FileProtocolHandler", "u"]
        );
        assert!(open_url("file:///x").is_err());
    }
}
