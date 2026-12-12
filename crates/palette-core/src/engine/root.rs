//! Engine: root search (plan palette-7 U4). One ranking over mode titles, plugin global actions
//! and quicklink-like rows: tier 0 = the title starts with the query, 1 = every query word starts
//! a title word, 2 = every word somewhere in the title, 3 = fuzzy (nucleo); inside a tier the
//! usage bonus ([`super::rank::bonus`]) then the candidate order decide. At most [`MAX`] rows.

use super::rank::Ranker;

/// Root rows shown for a typed query.
pub const MAX: usize = 6;
/// Synthetic item ids start with this (never a plugin id: control char).
pub const MARK: char = '\u{1f}';

/// One candidate: its title and usage bonus.
#[derive(Debug, Clone, Copy)]
pub struct Cand<'a> {
    pub title: &'a str,
    pub bonus: f32,
}

fn tier(title: &str, q: &str, words: &[&str]) -> Option<u8> {
    let t = title.to_lowercase();
    if t.starts_with(q) {
        return Some(0);
    }
    let tw: Vec<&str> = t
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.iter().all(|w| tw.iter().any(|x| x.starts_with(w))) {
        return Some(1);
    }
    if words.iter().all(|w| t.contains(w)) {
        return Some(2);
    }
    None
}

/// Indices of the best `max` candidates for `query` (empty query = none).
pub fn rank(r: &mut Ranker, cands: &[Cand], query: &str, max: usize) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let words: Vec<&str> = q.split_whitespace().collect();
    // (tier, key, index); key = bonus for word tiers, fuzzy score + bonus for tier 3
    let mut hits: Vec<(u8, f32, usize)> = Vec::new();
    let mut rest: Vec<usize> = Vec::new();
    for (i, c) in cands.iter().enumerate() {
        match tier(c.title, &q, &words) {
            Some(t) => hits.push((t, c.bonus, i)),
            None => rest.push(i),
        }
    }
    let scores = r.fuzzy_each(rest.iter().map(|&i| cands[i].title), &q);
    for (i, s) in rest.into_iter().zip(scores) {
        if let Some(s) = s {
            hits.push((3, s as f32 + cands[i].bonus * 16.0, i));
        }
    }
    hits.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    hits.into_iter().take(max).map(|h| h.2).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(title: &str) -> Cand<'_> {
        Cand { title, bonus: 0.0 }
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
        assert_eq!(rank(&mut r, &cands, "net", 6), [3, 2, 4]);
        assert_eq!(rank(&mut r, &cands, "trnsl", 6), [1], "fuzzy keeps typos");
        assert!(rank(&mut r, &cands, "", 6).is_empty());
        assert_eq!(rank(&mut r, &cands, "net", 1), [3]);
        // the bonus reorders inside a tier only
        let mut b = cands;
        b[4].bonus = 0.999;
        b[2].bonus = 0.5;
        assert_eq!(rank(&mut r, &b, "net", 6), [3, 2, 4]);
        b[3].title = "Other networks";
        assert_eq!(rank(&mut r, &b, "net", 6), [2, 3, 4]);
    }
}
