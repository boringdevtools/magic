use std::path::PathBuf;

/// Fuzzy subsequence match of `query` against `paths` (case-insensitive; spaces ignored).
/// Returns `(score, index)` best first; ties keep input order. Empty query matches all with 0.
/// Bonuses: consecutive chars, word starts, matches in the basename; shorter paths win ties.
pub fn files(paths: &[PathBuf], query: &str) -> Vec<(i32, usize)> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    let mut out: Vec<(i32, usize)> = paths
        .iter()
        .enumerate()
        .filter_map(|(i, p)| score(&p.to_string_lossy(), &q).map(|s| (s, i)))
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    out
}

fn score(path: &str, q: &[char]) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    let chars: Vec<char> = path.chars().collect();
    let base = chars
        .iter()
        .rposition(|&c| c == '/' || c == '\\')
        .map_or(0, |i| i + 1);
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    // Greedy forward match, then walk back to tighten the span.
    let (mut qi, mut end) = (0, 0);
    for (i, &c) in lower.iter().enumerate() {
        if c == q[qi] {
            qi += 1;
            if qi == q.len() {
                end = i;
                break;
            }
        }
    }
    if qi < q.len() {
        return None;
    }
    let mut pos = vec![0; q.len()];
    let mut ti = end as isize;
    for k in (0..q.len()).rev() {
        while lower[ti as usize] != q[k] {
            ti -= 1;
        }
        pos[k] = ti as usize;
        ti -= 1;
    }
    let mut s = 0i32;
    for (k, &p) in pos.iter().enumerate() {
        s += 10;
        let prev = p.checked_sub(1).map(|i| chars[i]);
        if prev.is_none_or(|c| matches!(c, '/' | '\\' | '_' | '-' | '.' | ' ')) {
            s += 8;
        }
        if k > 0 && pos[k - 1] + 1 == p {
            s += 12;
        }
        if p >= base {
            s += 6;
        }
    }
    s -= (end - pos[0]) as i32 / 2; // gap span
    s -= chars.len() as i32 / 8; // length
    if lower[base..]
        .iter()
        .collect::<String>()
        .starts_with(&q.iter().collect::<String>())
    {
        s += 30;
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(v: &[&str]) -> Vec<PathBuf> {
        v.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn subsequence_only() {
        let v = p(&["src/main.rs", "README.md"]);
        assert_eq!(
            files(&v, "smr").iter().map(|x| x.1).collect::<Vec<_>>(),
            [0]
        );
        assert!(files(&v, "zzz").is_empty());
    }

    #[test]
    fn basename_beats_dir() {
        let v = p(&["main/other.rs", "src/main.rs"]);
        assert_eq!(files(&v, "main")[0].1, 1);
    }

    #[test]
    fn case_insensitive_and_empty() {
        let v = p(&["Foo/Bar.TXT", "x"]);
        assert_eq!(files(&v, "bar.txt")[0].1, 0);
        assert_eq!(files(&v, ""), [(0, 0), (0, 1)]);
    }

    #[test]
    fn consecutive_beats_scattered() {
        let v = p(&["a_b_c_d.rs", "abcd.rs"]);
        assert_eq!(files(&v, "abcd")[0].1, 1);
    }

    #[test]
    fn ties_keep_input_order() {
        let v = p(&["a/x.rs", "b/x.rs"]);
        assert_eq!(
            files(&v, "x.rs").iter().map(|x| x.1).collect::<Vec<_>>(),
            [0, 1]
        );
    }
}
