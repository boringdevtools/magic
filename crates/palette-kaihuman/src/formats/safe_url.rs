//! `http:`/`https:` URL check. REF `formats/safe-url.ts`.
//!
//! No `url` crate is a dependency, so the WHATWG steps that matter for the scheme check are done
//! by hand: strip leading/trailing C0 controls and spaces, drop tab/CR/LF anywhere, read the
//! scheme case-insensitively, require a non-empty host after any run of `/` or `\`. Hosts are
//! otherwise not validated beyond forbidden characters (unverified against `new URL` for exotic
//! hosts such as IDNA failures or bad IPv6).

/// A URL known to use `http:` or `https:`; the only kind that may reach an `href`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafeUrl(String);

impl SafeUrl {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for SafeUrl {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

fn is_http_url(value: &str) -> bool {
    let value = value.trim_matches(|c: char| c <= ' ');
    let cleaned: String = value
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let Some((scheme, rest)) = cleaned.split_once(':') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let rest = rest.trim_start_matches(['/', '\\']);
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port
            .find(']')
            .map_or(host_port, |end| &host_port[..=end])
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    !host.is_empty()
        && !host
            .chars()
            .any(|c| c <= ' ' || matches!(c, '<' | '>' | '^' | '|' | '%' | '"' | '`' | '{' | '}'))
}

/// Returns the trimmed original text when it is an `http(s)` URL.
pub fn to_safe_url(value: &str) -> Option<SafeUrl> {
    let trimmed = value.trim();
    if trimmed.is_empty() || !is_http_url(trimmed) {
        return None;
    }
    Some(SafeUrl(trimmed.to_string()))
}

/// `to_safe_url` for optional user-typed fields, where "no link" is `None`.
pub fn safe_href(url: Option<&str>) -> Option<SafeUrl> {
    url.and_then(to_safe_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_http_and_https() {
        for (input, want) in [
            ("https://a.example/x", "https://a.example/x"),
            ("http://a.example/x?q=1#h", "http://a.example/x?q=1#h"),
            ("  https://a.example/x  ", "https://a.example/x"),
        ] {
            assert_eq!(to_safe_url(input).unwrap().as_str(), want);
        }
    }

    #[test]
    fn rejects_other_schemes_and_junk() {
        for value in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "  javascript:alert(1)",
            "java\tscript:alert(1)",
            "\tjavascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
            "file:///etc/passwd",
            "//evil.example/x",
            "/relative",
            "",
            "https://",
            "http:",
        ] {
            assert_eq!(to_safe_url(value), None, "{value:?}");
        }
    }

    #[test]
    fn safe_href_is_none_for_anything_but_http() {
        assert_eq!(
            safe_href(Some("https://a.example")).unwrap().as_str(),
            "https://a.example"
        );
        assert_eq!(safe_href(Some("javascript:alert(1)")), None);
        assert_eq!(safe_href(None), None);
    }
}
