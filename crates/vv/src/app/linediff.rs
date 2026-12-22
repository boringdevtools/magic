//! Line diff: common prefix/suffix, then Myers on the middle with a cost cap.

/// One run of differing lines (0-based). `new_len == 0`: lines were removed before
/// `new_start`; `old_len == 0`: lines were added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hunk {
    pub new_start: usize,
    pub new_len: usize,
    pub old_start: usize,
    pub old_len: usize,
}

/// Most edits searched for; beyond it the whole middle is one changed hunk.
const MAX_COST: usize = 1000;

pub fn diff(old: &[String], new: &[String]) -> Vec<Hunk> {
    let pre = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suf = old[pre..]
        .iter()
        .rev()
        .zip(new[pre..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a, b) = (&old[pre..old.len() - suf], &new[pre..new.len() - suf]);
    let whole = Hunk {
        new_start: pre,
        new_len: b.len(),
        old_start: pre,
        old_len: a.len(),
    };
    if a.is_empty() && b.is_empty() {
        return Vec::new();
    }
    if a.is_empty() || b.is_empty() {
        return vec![whole];
    }
    let Some(edits) = myers(a, b) else {
        return vec![whole];
    };
    let mut out: Vec<Hunk> = Vec::new();
    for (x, y, del) in edits {
        let (x, y) = (x + pre, y + pre);
        let (dx, dy) = (usize::from(del), usize::from(!del));
        match out.last_mut() {
            Some(h) if h.old_start + h.old_len == x && h.new_start + h.new_len == y => {
                h.old_len += dx;
                h.new_len += dy;
            }
            _ => out.push(Hunk {
                new_start: y,
                new_len: dy,
                old_start: x,
                old_len: dx,
            }),
        }
    }
    out
}

/// Shortest edit script as `(old index, new index, is deletion)` in order.
fn myers(a: &[String], b: &[String]) -> Option<Vec<(usize, usize, bool)>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = ((n + m) as usize).min(MAX_COST) as isize;
    // v[k + off] = furthest x on diagonal k = x - y.
    let off = max + 1;
    let mut v = vec![0isize; 2 * max as usize + 3];
    // trace[d] = v[-d..=d] after step d.
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let down = |k: isize, d: isize, at: &dyn Fn(isize) -> isize| {
        k == -d || (k != d && at(k - 1) < at(k + 1))
    };
    for d in 0..=max {
        for k in (-d..=d).step_by(2) {
            let at = |k: isize| v[(k + off) as usize];
            let mut x = if d == 0 {
                0
            } else if down(k, d, &at) {
                at(k + 1)
            } else {
                at(k - 1) + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(k + off) as usize] = x;
            if x >= n && y >= m {
                let mut edits = Vec::with_capacity(d as usize);
                let (mut x, mut y) = (n, m);
                for d in (1..=d).rev() {
                    let prev = &trace[d as usize - 1];
                    let at = |k: isize| prev[(k + d - 1) as usize];
                    let k = x - y;
                    let ins = down(k, d, &at);
                    let pk = if ins { k + 1 } else { k - 1 };
                    x = at(pk);
                    y = x - pk;
                    edits.push((x as usize, y as usize, !ins));
                }
                edits.reverse();
                return Some(edits);
            }
        }
        trace.push(v[(off - d) as usize..=(off + d) as usize].to_vec());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.chars().map(String::from).collect()
    }

    /// Replaying the hunks on `old` gives `new`.
    fn check(old: &str, new: &str) -> Vec<Hunk> {
        let (a, b) = (lines(old), lines(new));
        let h = diff(&a, &b);
        let mut out = a.clone();
        for h in h.iter().rev() {
            out.splice(
                h.old_start..h.old_start + h.old_len,
                b[h.new_start..h.new_start + h.new_len].iter().cloned(),
            );
        }
        assert_eq!(out, b, "{old} -> {new}: {h:?}");
        h
    }

    #[test]
    fn hunks_replay() {
        assert!(check("abc", "abc").is_empty());
        for (a, b) in [
            ("", "abc"),
            ("abc", ""),
            ("abcabba", "cbabac"),
            ("abcdef", "abXdeYf"),
            ("aaaa", "aa"),
            ("xabc", "abcx"),
        ] {
            check(a, b);
        }
        assert_eq!(check("abcde", "abXde").len(), 1);
        assert_eq!(check("abcde", "aXcdYe").len(), 2);
    }

    #[test]
    fn over_the_cap_is_one_changed_hunk() {
        let a: Vec<String> = (0..3000).map(|i| format!("a{i}")).collect();
        let mut b: Vec<String> = (0..3000).map(|i| format!("b{i}")).collect();
        b[1500] = a[1500].clone();
        assert_eq!(
            diff(&a, &b),
            [Hunk {
                new_start: 0,
                new_len: 3000,
                old_start: 0,
                old_len: 3000
            }]
        );
    }
}
