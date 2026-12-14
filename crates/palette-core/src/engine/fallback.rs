//! Engine: `[fallback] order` (plan palette-7 U6). The rows under the root results for what is
//! typed: `search` (every web-search row), `search:<engine>` (that engine's row), or a mode id
//! (`run` = `runner`): a `main` mode lists its own answer, another mode an offer row that enters
//! it with the text. Absent `[fallback]` = today's rows exactly (the engine is not asked).

use super::alias::Problem;

/// One entry of the order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// `search` (`None`) or `search:<engine>` (lowercase engine name).
    Search(Option<String>),
    Mode(String),
}

/// Parse `order` against the known mode ids; unknown entries are skipped with a problem line
/// (plugin ids, with a `.`, only once plugins are loaded).
pub fn parse(order: &[String], ids: &[String], plugins_loaded: bool) -> (Vec<Entry>, Vec<Problem>) {
    let mut out = Vec::new();
    let mut problems = Vec::new();
    for raw in order {
        let e = raw.trim();
        let entry = if e == "search" {
            Some(Entry::Search(None))
        } else if let Some(n) = e.strip_prefix("search:").filter(|n| !n.is_empty()) {
            Some(Entry::Search(Some(n.to_lowercase())))
        } else {
            let id = if e == "run" { "runner" } else { e };
            if ids.iter().any(|i| i == id) {
                Some(Entry::Mode(id.to_string()))
            } else if !plugins_loaded && id.contains('.') {
                continue;
            } else {
                None
            }
        };
        match entry {
            Some(x) if !out.contains(&x) => out.push(x),
            Some(_) => {}
            None => problems.push(Problem {
                text: format!("palette.toml: fallback: unknown entry \"{e}\" (skipped)"),
                plugin: e.contains('.'),
            }),
        }
    }
    (out, problems)
}

/// Whether a web-search row id (`web:<engine>:<query>`) belongs to `engine`.
pub fn is_engine(item_id: &str, engine: &str) -> bool {
    item_id
        .strip_prefix("web:")
        .and_then(|r| r.split_once(':'))
        .is_some_and(|(e, _)| e == engine)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn fallback_unknown_skipped() {
        let ids = s(&["search", "ask", "translate", "files", "runner"]);
        let (e, p) = parse(
            &s(&["search:Google", "ask", "foo", "run", "ask", "kh.x"]),
            &ids,
            false,
        );
        assert_eq!(
            e,
            [
                Entry::Search(Some("google".into())),
                Entry::Mode("ask".into()),
                Entry::Mode("runner".into()),
            ]
        );
        assert_eq!(p.len(), 1);
        assert_eq!(
            p[0].text,
            "palette.toml: fallback: unknown entry \"foo\" (skipped)"
        );
        let (_, p) = parse(&s(&["kh.x"]), &ids, true);
        assert!(p[0].plugin);
        assert!(is_engine("web:google:rust book", "google"));
        assert!(!is_engine("web:ddg:rust", "google"));
    }
}
