//! Pure-logic helpers and tiny file stores shared by `env` (ee), `repo` (eee)
//! and `run` (rr). Formats match the original ee tools byte for byte so
//! existing `~/.config/{envvars,eee,rr}` state keeps working.

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

/// `$HOME` as a path.
pub fn home() -> anyhow::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("HOME environment variable must be set"))
}

/// Parse "name\tcount" lines into a counts map. Malformed lines are skipped.
pub fn parse_counts<R: BufRead>(reader: R) -> HashMap<String, u64> {
    reader
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| {
            let mut parts = l.splitn(2, '\t');
            let name = parts.next()?.to_string();
            let count = parts.next()?.parse::<u64>().ok()?;
            Some((name, count))
        })
        .collect()
}

/// Serialize a counts map back to "name\tcount\n..." form.
pub fn format_counts(counts: &HashMap<String, u64>) -> String {
    counts
        .iter()
        .map(|(name, count)| format!("{name}\t{count}"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// Parse newline-delimited MRU history, dropping blank lines.
pub fn parse_history<R: BufRead>(reader: R) -> Vec<String> {
    reader
        .lines()
        .map_while(Result::ok)
        .filter(|l| !l.trim().is_empty())
        .collect()
}

/// Serialize an MRU history list back to newline-delimited form.
pub fn format_history(history: &[String]) -> String {
    history.join("\n") + "\n"
}

/// Move `item` to the front of `history`, removing any existing occurrence.
pub fn record_mru(history: &mut Vec<String>, item: &str) {
    history.retain(|h| h != item);
    history.insert(0, item.to_string());
}

/// Case-insensitive substring filter over `items`, keyed by `key`.
pub fn filter_by_substring<'a, T, F>(items: &'a [T], query: &str, key: F) -> Vec<&'a T>
where
    F: Fn(&T) -> &str,
{
    let q = query.to_lowercase();
    if q.is_empty() {
        items.iter().collect()
    } else {
        items
            .iter()
            .filter(|i| key(i).to_lowercase().contains(&q))
            .collect()
    }
}

/// Order `entries` MRU-first: history entries that still exist, in history
/// order, followed by any remaining entries in their original order.
pub fn mru_order(entries: &[String], history: &[String]) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for h in history {
        if entries.contains(h) {
            result.push(h.clone());
        }
    }
    for e in entries {
        if !result.contains(e) {
            result.push(e.clone());
        }
    }
    result
}

/// Parse "timestamp\tname" log lines, counting only entries at or after
/// `cutoff` (unix seconds). Used for `eee`'s recency-windowed sort.
pub fn parse_windowed_counts<R: BufRead>(reader: R, cutoff: u64) -> HashMap<String, u64> {
    let mut counts = HashMap::new();
    for line in reader.lines().map_while(Result::ok) {
        let mut parts = line.splitn(2, '\t');
        if let (Some(ts_str), Some(name)) = (parts.next(), parts.next())
            && let Ok(ts) = ts_str.parse::<u64>()
            && ts >= cutoff
        {
            *counts.entry(name.to_string()).or_insert(0) += 1;
        }
    }
    counts
}

/// Load a counts file; missing/unreadable yields an empty map.
pub fn load_counts(path: &Path) -> HashMap<String, u64> {
    fs::File::open(path)
        .map(|f| parse_counts(BufReader::new(f)))
        .unwrap_or_default()
}

/// Bump the count for `name` in the counts file (errors ignored).
pub fn increment_count(path: &Path, name: &str) {
    let mut counts = load_counts(path);
    *counts.entry(name.to_string()).or_insert(0) += 1;
    let _ = fs::write(path, format_counts(&counts));
}

/// Load an MRU history file; missing/unreadable yields an empty list.
pub fn load_history(path: &Path) -> Vec<String> {
    fs::File::open(path)
        .map(|f| parse_history(BufReader::new(f)))
        .unwrap_or_default()
}

/// Record `name` as most recently used in the history file (errors ignored).
pub fn record_usage(path: &Path, name: &str) {
    let mut history = load_history(path);
    record_mru(&mut history, name);
    let _ = fs::write(path, format_history(&history));
}

/// `(name, count)` pairs, descending by count then alphabetical.
/// With `skip_zero`, never-used names are dropped.
pub fn usage_entries(
    names: &[String],
    counts: &HashMap<String, u64>,
    skip_zero: bool,
) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = names
        .iter()
        .map(|n| (n.clone(), counts.get(n).copied().unwrap_or(0)))
        .filter(|(_, c)| !skip_zero || *c > 0)
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

/// Single-quote `s` for POSIX shells.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Single-quote `s` for fish: inside fish single quotes `\` and `'` are escaped with `\`.
pub fn fish_quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// Quote for the shell named by `MAGIC_SHELL` (set to `fish` by the fish wrapper), else POSIX.
pub fn shell_quote(s: &str) -> String {
    if std::env::var("MAGIC_SHELL").as_deref() == Ok("fish") {
        fish_quote(s)
    } else {
        sh_quote(s)
    }
}

/// When stdout is a terminal the binary was run directly (not via the `ee`/`eee`
/// wrapper), so its `cd`/`source` line is just printed, never eval'd. Say how to fix it.
pub fn warn_if_not_wrapped() {
    use std::io::IsTerminal;
    if io::stdout().is_terminal() {
        eprintln!(
            "magic: not run through the shell wrapper, so the shell cannot cd/source; \
             add `eval \"$(magic init zsh)\"` (or bash/fish) to your rc file and use ee/eee"
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fish_quote_escapes() {
        assert_eq!(super::fish_quote("a b"), "'a b'");
        assert_eq!(super::fish_quote("it's"), "'it\\'s'");
        assert_eq!(super::fish_quote("a\\'; x #"), "'a\\\\\\'; x #'");
    }

    #[test]
    fn sh_quote_escapes() {
        assert_eq!(super::sh_quote("a b"), "'a b'");
        assert_eq!(super::sh_quote("it's"), "'it'\\''s'");
    }

    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parse_counts_reads_valid_lines() {
        let counts = parse_counts("foo\t3\nbar\t7\n".as_bytes());
        assert_eq!(counts.get("foo"), Some(&3));
        assert_eq!(counts.get("bar"), Some(&7));
        assert_eq!(counts.len(), 2);
    }

    #[test]
    fn parse_counts_skips_malformed_lines() {
        let counts = parse_counts("foo\tnotanumber\nbar\n\tbaz\nok\t1\n".as_bytes());
        assert_eq!(counts.len(), 1);
        assert_eq!(counts.get("ok"), Some(&1));
    }

    #[test]
    fn counts_round_trip() {
        let mut counts = HashMap::new();
        counts.insert("a".to_string(), 1u64);
        counts.insert("b".to_string(), 42u64);
        let parsed = parse_counts(format_counts(&counts).as_bytes());
        assert_eq!(parsed, counts);
    }

    #[test]
    fn parse_history_drops_blank_lines() {
        let history = parse_history("one\n\ntwo\n   \nthree\n".as_bytes());
        assert_eq!(history, vec!["one", "two", "three"]);
    }

    #[test]
    fn history_round_trip() {
        let history = s(&["a", "b", "c"]);
        let parsed = parse_history(format_history(&history).as_bytes());
        assert_eq!(parsed, history);
    }

    #[test]
    fn record_mru_moves_existing_item_to_front() {
        let mut history = s(&["a", "b", "c"]);
        record_mru(&mut history, "b");
        assert_eq!(history, vec!["b", "a", "c"]);
    }

    #[test]
    fn record_mru_inserts_new_item_at_front() {
        let mut history = s(&["a", "b"]);
        record_mru(&mut history, "z");
        assert_eq!(history, vec!["z", "a", "b"]);
    }

    #[test]
    fn record_mru_dedupes_repeats() {
        let mut history = s(&["a"]);
        record_mru(&mut history, "a");
        record_mru(&mut history, "a");
        assert_eq!(history, s(&["a"]));
    }

    #[test]
    fn filter_by_substring_empty_query_returns_all() {
        let items = s(&["Alpha", "beta"]);
        assert_eq!(filter_by_substring(&items, "", |x| x.as_str()).len(), 2);
    }

    #[test]
    fn filter_by_substring_is_case_insensitive() {
        let items = s(&["Alpha", "beta", "gamma"]);
        let result = filter_by_substring(&items, "ETA", |x| x.as_str());
        assert_eq!(result, vec![&"beta".to_string()]);
    }

    #[test]
    fn filter_by_substring_no_match_returns_empty() {
        let items = s(&["Alpha"]);
        assert!(filter_by_substring(&items, "zzz", |x| x.as_str()).is_empty());
    }

    #[test]
    fn mru_order_puts_history_first_then_remaining() {
        let r = mru_order(&s(&["a", "b", "c", "d"]), &s(&["c", "a"]));
        assert_eq!(r, vec!["c", "a", "b", "d"]);
    }

    #[test]
    fn mru_order_ignores_history_entries_no_longer_present() {
        let r = mru_order(&s(&["a", "b"]), &s(&["ghost", "b"]));
        assert_eq!(r, vec!["b", "a"]);
    }

    #[test]
    fn mru_order_empty_history_preserves_entry_order() {
        let e = s(&["x", "y"]);
        assert_eq!(mru_order(&e, &[]), e);
    }

    #[test]
    fn parse_windowed_counts_excludes_entries_before_cutoff() {
        let counts = parse_windowed_counts("100\told\n200\tnew\n300\tnew\n".as_bytes(), 200);
        assert_eq!(counts.get("old"), None);
        assert_eq!(counts.get("new"), Some(&2));
    }

    #[test]
    fn parse_windowed_counts_skips_malformed_lines() {
        let counts = parse_windowed_counts("notanumber\tname\n200\tname\n".as_bytes(), 0);
        assert_eq!(counts.get("name"), Some(&1));
    }

    #[test]
    fn usage_entries_sorts_desc_then_alpha_and_can_skip_zero() {
        let names = s(&["b", "a", "c"]);
        let mut counts = HashMap::new();
        counts.insert("a".to_string(), 2u64);
        counts.insert("b".to_string(), 2u64);
        let all = usage_entries(&names, &counts, false);
        assert_eq!(all[0].0, "a");
        assert_eq!(all[1].0, "b");
        assert_eq!(all[2], ("c".to_string(), 0));
        assert_eq!(usage_entries(&names, &counts, true).len(), 2);
    }

    #[test]
    fn file_stores_round_trip() {
        let dir = std::env::temp_dir().join(format!("magic-util-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let counts = dir.join("counts");
        let hist = dir.join("hist");
        increment_count(&counts, "x");
        increment_count(&counts, "x");
        assert_eq!(load_counts(&counts).get("x"), Some(&2));
        record_usage(&hist, "a");
        record_usage(&hist, "b");
        assert_eq!(load_history(&hist), vec!["b", "a"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
