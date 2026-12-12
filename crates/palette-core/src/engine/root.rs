//! Engine: root search (plan palette-7 U4). One ranking over mode titles, plugin global actions
//! and quicklink-like rows: tier 0 = the title starts with the query, 1 = every query word starts
//! a title word, 2 = every word somewhere in the title, 3 = fuzzy (nucleo); inside a tier the
//! usage bonus ([`super::rank::bonus`]) then the candidate order decide. Each candidate names
//! the weakest tier it may show with ([`Cand::max_tier`]): modes and tools only for strong
//! matches (0-1, at most [`MAX`] of them), global actions down to a substring (2, as the old
//! Actions section matched).

use super::rank::Ranker;

/// Mode / tool rows shown for a typed query.
pub const MAX: usize = 6;
/// Tiers.
pub const STARTS: u8 = 0;
pub const WORD: u8 = 1;
pub const SUBSTRING: u8 = 2;
pub const FUZZY: u8 = 3;
/// Synthetic item ids start with this (never a plugin id: control char).
pub const MARK: char = '\u{1f}';

/// One candidate: its title and usage bonus.
#[derive(Debug, Clone, Copy)]
pub struct Cand<'a> {
    pub title: &'a str,
    pub bonus: f32,
    /// Weakest tier this candidate is listed with.
    pub max_tier: u8,
}

/// Tier of a lowercase title.
fn tier(t: &str, q: &str, words: &[&str]) -> Option<u8> {
    if t.starts_with(q) {
        return Some(STARTS);
    }
    let word_start = |w: &str| {
        t.split(|c: char| !c.is_alphanumeric())
            .any(|x| x.starts_with(w))
    };
    if words.iter().all(|w| word_start(w)) {
        return Some(WORD);
    }
    if words.iter().all(|w| t.contains(w)) {
        return Some(SUBSTRING);
    }
    None
}

fn lower_into(buf: &mut String, s: &str) {
    buf.clear();
    if s.is_ascii() {
        buf.push_str(s);
        buf.make_ascii_lowercase();
    } else {
        buf.extend(s.chars().flat_map(char::to_lowercase));
    }
}

/// `(tier, index)` of the candidates for `query`, best first (empty query = none).
pub fn rank(r: &mut Ranker, cands: &[Cand], query: &str) -> Vec<(u8, usize)> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let words: Vec<&str> = q.split_whitespace().collect();
    // (tier, key, index); key = bonus for word tiers, fuzzy score + bonus for tier 3
    let mut hits: Vec<(u8, f32, usize)> = Vec::new();
    let mut rest: Vec<usize> = Vec::new();
    let mut buf = String::new();
    for (i, c) in cands.iter().enumerate() {
        lower_into(&mut buf, c.title);
        match tier(&buf, &q, &words) {
            Some(t) if t <= c.max_tier => hits.push((t, c.bonus, i)),
            Some(_) => {}
            None if c.max_tier >= FUZZY => rest.push(i),
            None => {}
        }
    }
    let scores = r.fuzzy_each(rest.iter().map(|&i| cands[i].title), &q);
    for (i, s) in rest.into_iter().zip(scores) {
        if let Some(s) = s {
            hits.push((FUZZY, s as f32 + cands[i].bonus * 16.0, i));
        }
    }
    hits.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    hits.into_iter().map(|h| (h.0, h.2)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(title: &str) -> Cand<'_> {
        Cand {
            title,
            bonus: 0.0,
            max_tier: FUZZY,
        }
    }

    fn idx(v: Vec<(u8, usize)>) -> Vec<usize> {
        v.into_iter().map(|x| x.1).collect()
    }

    #[test]
    fn root_prefers_word_prefix() {
        let cands = [
            c("Search the web"),
            c("Translate"),
            c("Wi-Fi networks"),
            c("Network settings"),
            c("Startnet"),
        ];
        let mut r = Ranker::default();
        // starts with > word prefix > substring
        assert_eq!(rank(&mut r, &cands, "net"), [(0, 3), (1, 2), (2, 4)]);
        assert_eq!(idx(rank(&mut r, &cands, "trnsl")), [1], "fuzzy keeps typos");
        assert!(rank(&mut r, &cands, "").is_empty());
        let mut strong = cands;
        for x in &mut strong {
            x.max_tier = WORD;
        }
        assert_eq!(idx(rank(&mut r, &strong, "net")), [3, 2]);
        assert!(rank(&mut r, &strong, "trnsl").is_empty());
        // the bonus reorders inside a tier only
        let mut b = cands;
        b[4].bonus = 0.999;
        b[2].bonus = 0.5;
        assert_eq!(idx(rank(&mut r, &b, "net")), [3, 2, 4]);
        b[3].title = "Other networks";
        assert_eq!(idx(rank(&mut r, &b, "net")), [2, 3, 4]);
    }
}
