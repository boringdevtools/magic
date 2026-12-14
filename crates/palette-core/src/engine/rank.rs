//! Engine: ranking. REF `filterModeItems`: every word of the query somewhere in the item, items whose
//! title holds every word first, otherwise the list keeps its own order. Beyond REF, a third tier
//! keeps fuzzy matches (nucleo) the word rule misses, best first, so typos still find something.
//! Items with `score` set keep the plugin's order unfiltered (plan section 3).

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::proto::Item;

/// One ranked item: index into the input and the title's matched char indices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked {
    pub index: usize,
    pub matched: Vec<u32>,
}

/// Reusable matcher state (nucleo allocates scratch space once).
pub struct Ranker {
    matcher: Matcher,
    buf: Vec<char>,
}

impl Default for Ranker {
    fn default() -> Self {
        Ranker {
            matcher: Matcher::new(Config::DEFAULT),
            buf: Vec::new(),
        }
    }
}

fn words(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split_whitespace()
        .map(String::from)
        .collect()
}

/// REF `filterModeItems` over `(title, subtitle)` pairs: indices, title tier first.
pub fn filter_words<'a>(
    items: impl Iterator<Item = (&'a str, &'a str)>,
    query: &str,
) -> Vec<usize> {
    let (mut in_title, elsewhere) = word_tiers(items, query);
    in_title.extend(elsewhere);
    in_title
}

/// The two word tiers of [`filter_words`]: every word in the title, else somewhere.
fn word_tiers<'a>(
    items: impl Iterator<Item = (&'a str, &'a str)>,
    query: &str,
) -> (Vec<usize>, Vec<usize>) {
    let words = words(query);
    let mut in_title = Vec::new();
    let mut elsewhere = Vec::new();
    for (i, (title, subtitle)) in items.enumerate() {
        if words.is_empty() {
            in_title.push(i);
            continue;
        }
        let t = title.to_lowercase();
        if words.iter().all(|w| t.contains(w.as_str())) {
            in_title.push(i);
            continue;
        }
        let all = format!("{t} {}", subtitle.to_lowercase());
        if words.iter().all(|w| all.contains(w.as_str())) {
            elsewhere.push(i);
        }
    }
    (in_title, elsewhere)
}

/// Largest usage bonus: just under one tier (plan palette-7 U3: `min(tier − ε, k·log2(1+s))`).
pub const BONUS_MAX: f32 = 0.999;
/// `k` of the bonus.
pub const BONUS_K: f64 = 0.25;
/// Fuzzy-score points one bonus unit is worth inside the fuzzy tier (about one matched char).
const FUZZY_SPAN: f32 = 16.0;

/// Bonus for a decayed usage score (0 = none).
pub fn bonus(score: f64) -> f32 {
    if score <= 0.0 {
        return 0.0;
    }
    ((BONUS_K * (1.0 + score).log2()) as f32).min(BONUS_MAX)
}

impl Ranker {
    fn pattern(query: &str) -> Pattern {
        Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart)
    }

    /// Fuzzy score of `text` against a parsed pattern.
    fn score(&mut self, p: &Pattern, text: &str) -> Option<u32> {
        let hay = Utf32Str::new(text, &mut self.buf);
        p.score(hay, &mut self.matcher)
    }

    /// Fuzzy-rank plain strings, best first (stable for equal scores). The perf budget target.
    pub fn fuzzy(&mut self, candidates: &[&str], query: &str) -> Vec<usize> {
        let p = Self::pattern(query);
        let mut hits: Vec<(u32, usize)> = candidates
            .iter()
            .enumerate()
            .filter_map(|(i, c)| self.score(&p, c).map(|s| (s, i)))
            .collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        hits.into_iter().map(|(_, i)| i).collect()
    }

    /// Fuzzy score of each candidate against `query` (`None` = no match); one pattern parse.
    pub fn fuzzy_each<'a>(
        &mut self,
        candidates: impl Iterator<Item = &'a str>,
        query: &str,
    ) -> Vec<Option<u32>> {
        let p = Self::pattern(query);
        candidates.map(|c| self.score(&p, c)).collect()
    }

    /// Title chars to highlight: fuzzy indices of the query in `title` (sorted, unique).
    pub fn highlight(&mut self, title: &str, query: &str) -> Vec<u32> {
        if query.trim().is_empty() {
            return Vec::new();
        }
        let p = Self::pattern(query);
        let mut idx = Vec::new();
        let hay = Utf32Str::new(title, &mut self.buf);
        if p.indices(hay, &mut self.matcher, &mut idx).is_none() {
            return Vec::new();
        }
        idx.sort_unstable();
        idx.dedup();
        idx
    }

    /// [`Ranker::rank`] plus a usage bonus per item (`bonus[i]` for `items[i]`, all 0 = none),
    /// applied inside a tier (plan palette-7 U3): it reorders the title-word tier, the
    /// elsewhere tier and the fuzzy tier (there: fuzzy score + bonus × one char), never across
    /// them. Rows with plugin `score` are one tier (the caller passes 0 unless the mode opted in).
    pub fn rank_bonus(&mut self, items: &[Item], query: &str, bonus: &[f32]) -> Vec<Ranked> {
        let b = |i: usize| bonus.get(i).copied().unwrap_or(0.0);
        if !bonus.iter().any(|x| *x > 0.0) {
            return self.rank(items, query);
        }
        let tiers = self.tiers(items, query);
        let mut out: Vec<usize> = Vec::with_capacity(items.len());
        for (fuzzy, mut tier) in tiers {
            if fuzzy {
                tier.sort_by(|x, y| {
                    let kx = x.0 as f32 + b(x.1) * FUZZY_SPAN;
                    let ky = y.0 as f32 + b(y.1) * FUZZY_SPAN;
                    ky.total_cmp(&kx).then(x.1.cmp(&y.1))
                });
            } else {
                // stable: equal bonus keeps the list's own order
                tier.sort_by(|x, y| b(y.1).total_cmp(&b(x.1)));
            }
            out.extend(tier.into_iter().map(|(_, i)| i));
        }
        out.into_iter()
            .map(|index| Ranked {
                index,
                matched: Vec::new(),
            })
            .collect()
    }

    /// Rank a mode's items for `query`: plugin order when any item carries `score`, else the word
    /// tiers, then the fuzzy tier. Empty query = all items in order.
    pub fn rank(&mut self, items: &[Item], query: &str) -> Vec<Ranked> {
        self.tiers(items, query)
            .into_iter()
            .flat_map(|(_, t)| t.into_iter().map(|(_, i)| i))
            .map(|index| Ranked {
                index,
                matched: Vec::new(),
            })
            .collect()
    }

    /// Tiers in order, each `(is_fuzzy, [(fuzzy score, index)])`, already in rank order.
    fn tiers(&mut self, items: &[Item], query: &str) -> Vec<(bool, Vec<(u32, usize)>)> {
        let q = query.trim();
        if q.is_empty() || items.iter().any(|i| i.score.is_some()) {
            return vec![(false, (0..items.len()).map(|i| (0, i)).collect())];
        }
        let (title, elsewhere) = word_tiers(
            items
                .iter()
                .map(|i| (i.title.as_str(), i.subtitle.as_deref().unwrap_or(""))),
            q,
        );
        let mut seen = vec![false; items.len()];
        for &i in title.iter().chain(&elsewhere) {
            seen[i] = true;
        }
        let p = Self::pattern(q);
        let mut fuzzy: Vec<(u32, usize)> = Vec::new();
        for (i, it) in items.iter().enumerate() {
            if seen[i] {
                continue;
            }
            let text = match &it.subtitle {
                Some(s) => format!("{} {s}", it.title),
                None => it.title.clone(),
            };
            if let Some(s) = self.score(&p, &text) {
                fuzzy.push((s, i));
            }
        }
        fuzzy.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        vec![
            (false, title.into_iter().map(|i| (0, i)).collect()),
            (false, elsewhere.into_iter().map(|i| (0, i)).collect()),
            (true, fuzzy),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, title: &str, subtitle: Option<&str>) -> Item {
        Item {
            subtitle: subtitle.map(String::from),
            ..Item::new(id, title)
        }
    }

    fn ids(items: &[Item], r: &[Ranked]) -> Vec<String> {
        r.iter().map(|x| items[x.index].id.clone()).collect()
    }

    #[test]
    fn engine_rank_filter_mode_items() {
        // REF: `keywords` is not in the protocol; a subtitle carries it here.
        let items = vec![
            item("a", "Review", Some("commit message")),
            item("b", "Commit message", None),
            item("c", "Commit", Some("unrelated")),
        ];
        let mut r = Ranker::default();
        assert_eq!(ids(&items, &r.rank(&items, "commit message")), ["b", "a"]);
        assert_eq!(ids(&items, &r.rank(&items, "  ")), ["a", "b", "c"]);
        assert_eq!(ids(&items, &r.rank(&items, "MESSAGE commit")), ["b", "a"]);
    }

    #[test]
    fn engine_rank_fuzzy_tier_and_score() {
        let items = vec![
            item("x", "Translate", None),
            item("y", "Settings", None),
            item("z", "Something else", None),
        ];
        let mut r = Ranker::default();
        // `trnslt` misses the word rule, the fuzzy tier keeps it.
        assert_eq!(ids(&items, &r.rank(&items, "trnslt")), ["x"]);
        assert_eq!(ids(&items, &r.rank(&items, "qqq")), Vec::<String>::new());
        let mut scored = items.clone();
        scored[1].score = Some(1.0);
        assert_eq!(ids(&scored, &r.rank(&scored, "qqq")), ["x", "y", "z"]);
    }

    #[test]
    fn engine_rank_highlight() {
        let mut r = Ranker::default();
        assert_eq!(r.highlight("Commit message", "cm"), vec![0, 7]);
        assert!(r.highlight("Commit", "").is_empty());
        assert!(r.highlight("Commit", "zz").is_empty());
        assert_eq!(r.fuzzy(&["abc", "xbc", "ab"], "ab"), vec![0, 2]);
    }

    #[test]
    fn bonus_never_crosses_a_tier() {
        assert_eq!(bonus(0.0), 0.0);
        assert!(bonus(1.0) > 0.0 && bonus(3.0) > bonus(1.0));
        assert_eq!(bonus(1e12), BONUS_MAX);
        let items = vec![
            item("t1", "Firefox", None),
            item("t2", "Firefox nightly", None),
            item("e", "Browser", Some("firefox")),
            item("f", "Fire fox", None),
        ];
        let mut r = Ranker::default();
        let huge = [0.0, 0.0, BONUS_MAX, BONUS_MAX];
        assert_eq!(
            ids(&items, &r.rank_bonus(&items, "firefox", &huge)),
            ["t1", "t2", "e", "f"]
        );
        // inside the title tier the bonus reorders
        let b = [0.0, 0.5, 0.0, 0.0];
        assert_eq!(
            ids(&items, &r.rank_bonus(&items, "firefox", &b)),
            ["t2", "t1", "e", "f"]
        );
        // all zero = plain rank
        assert_eq!(
            r.rank_bonus(&items, "firefox", &[0.0; 4]),
            r.rank(&items, "firefox")
        );
    }
}
