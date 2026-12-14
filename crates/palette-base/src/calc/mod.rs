//! Built-in mode `k` (convert) and its inline offers for the main search.
//!
//! Port of REF `palette/convert.ts`. Colors, number bases, arithmetic, timestamps and metric/US
//! units (and pixels) answer in the main search when the text is clearly a conversion; behind
//! `>k` plain integers, Lorem ipsum and letter case join. Enter copies (`copy` = title).

pub mod color;
pub mod currency;
pub mod generators;
pub mod history;
pub mod math;
pub mod percent;
pub mod text;
pub mod time;
pub mod tz;
pub mod units;

use palette_core::proto::Item;

use std::path::PathBuf;

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, ItemAction};

/// One result row: title = value, subtitle = what it is, Enter copies the value.
fn item(id: &str, value: String, subtitle: String) -> Item {
    Item {
        id: format!("convert:{id}"),
        subtitle: Some(subtitle),
        copy: Some(value.clone()),
        // Computed from the query: keep it, the host must not fuzzy-filter it away.
        score: Some(0.0),
        ..Item::new(format!("convert:{id}"), value)
    }
}

fn grouped(group: &str, items: Vec<Item>) -> Vec<Item> {
    items
        .into_iter()
        .map(|mut i| {
            i.section = Some(group.to_string());
            i
        })
        .collect()
}

/// What the palette converts `query` into, by kind. `all` (for `>k`) adds plain decimal numbers,
/// Lorem ipsum and, for text nothing else reads, letter case.
pub fn conversion_items(query: &str, all: bool) -> Vec<Item> {
    let text = query.trim();
    if text.is_empty() {
        return Vec::new();
    }
    // `=` at the root: calculator only (also `>k = 2+3`).
    if let Some(expr) = text.strip_prefix('=') {
        let expr = expr.trim();
        let mut r = grouped("Math", percent::percent_items(expr));
        r.extend(grouped("Math", math::math_items(expr)));
        return r;
    }
    let mut read = Vec::new();
    read.extend(grouped("Generate", generators::generator_items(text)));
    read.extend(grouped("Color", color::color_items(text)));
    read.extend(grouped("Math", percent::percent_items(text)));
    read.extend(grouped("Math", math::math_items(text)));
    read.extend(grouped("Number", math::number_items(text, all)));
    read.extend(grouped("Time", time::time_items(text)));
    read.extend(grouped("Time", tz::tz_items(text)));
    read.extend(grouped("Units", units::unit_items(text)));
    if all {
        read.extend(grouped("Lorem ipsum", text::lorem_items(text)));
    }
    if read.is_empty() && all {
        return grouped("Case", text::case_items(text));
    }
    read
}

/// JS `Number.prototype.toString` for a finite or special f64.
pub(crate) fn js_num(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v == 0.0 {
        return "0".into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-Infinity" } else { "Infinity" }.into();
    }
    let sign = if v < 0.0 { "-" } else { "" };
    let sci = format!("{:e}", v.abs());
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let e: i32 = exp.parse().unwrap_or(0);
    let k = digits.len() as i32;
    let n = e + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let x = n - 1;
        let sg = if x < 0 { '-' } else { '+' };
        if k == 1 {
            format!("{digits}e{sg}{}", x.abs())
        } else {
            format!("{}.{}e{sg}{}", &digits[..1], &digits[1..], x.abs())
        }
    };
    format!("{sign}{body}")
}

/// JS `Number(v.toPrecision(p))`.
pub(crate) fn to_precision(v: f64, p: usize) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    format!("{:.*e}", p - 1, v).parse().unwrap_or(v)
}

/// JS `Math.round` (ties toward +infinity).
pub(crate) fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

/// Five significant digits, never in exponent form: `3.1069`, `16404`.
pub(crate) fn formatted(v: f64) -> String {
    let v = to_precision(v, 5);
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-∞" } else { "∞" }.into();
    }
    let s = format!("{v}");
    match s.split_once('.') {
        Some((_, frac)) if frac.len() > 20 => {
            let r = format!("{v:.20}");
            r.trim_end_matches('0').trim_end_matches('.').to_string()
        }
        _ => s,
    }
}

/// A character cursor for the small hand-written parsers.
pub(crate) struct Cur {
    c: Vec<char>,
    pub i: usize,
}

impl Cur {
    pub fn new(s: &str) -> Cur {
        Cur {
            c: s.chars().collect(),
            i: 0,
        }
    }

    pub fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }

    pub fn end(&self) -> bool {
        self.i >= self.c.len()
    }

    pub fn eat(&mut self, ch: char) -> bool {
        if self.peek() == Some(ch) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    /// Case-insensitive literal.
    pub fn lit(&mut self, s: &str) -> bool {
        let n = s.chars().count();
        if self.i + n > self.c.len() {
            return false;
        }
        let ok = self.c[self.i..self.i + n]
            .iter()
            .zip(s.chars())
            .all(|(a, b)| a.to_lowercase().eq(b.to_lowercase()));
        if ok {
            self.i += n;
        }
        ok
    }

    /// Skips whitespace; how many characters.
    pub fn ws(&mut self) -> usize {
        let s = self.i;
        while self.peek().is_some_and(char::is_whitespace) {
            self.i += 1;
        }
        self.i - s
    }

    /// `\s*[,\s]\s*`
    pub fn sep(&mut self) -> bool {
        let n = self.ws();
        if self.eat(',') {
            self.ws();
            true
        } else {
            n > 0
        }
    }

    pub fn digits(&mut self) -> String {
        let s = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        self.c[s..self.i].iter().collect()
    }

    /// `\d+(?:\.\d+)?`
    pub fn decimal(&mut self) -> Option<String> {
        let mut t = self.digits();
        if t.is_empty() {
            return None;
        }
        if self.peek() == Some('.') && self.c.get(self.i + 1).is_some_and(char::is_ascii_digit) {
            self.i += 1;
            t.push('.');
            t.push_str(&self.digits());
        }
        Some(t)
    }

    /// `\d+(?:[.,]\d+)?`
    pub fn decimal_comma(&mut self) -> Option<String> {
        let mut t = self.digits();
        if t.is_empty() {
            return None;
        }
        let sep = self.peek().filter(|c| *c == '.' || *c == ',');
        if let Some(sep) = sep
            && self.c.get(self.i + 1).is_some_and(char::is_ascii_digit)
        {
            self.i += 1;
            t.push(sep);
            t.push_str(&self.digits());
        }
        Some(t)
    }

    pub fn rest(&self) -> String {
        self.c[self.i.min(self.c.len())..].iter().collect()
    }
}

struct Convert {
    meta: ModeMeta,
    rates: PathBuf,
    history: PathBuf,
}

/// Registry constructor (signature frozen).
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Convert {
        meta: ctx.meta,
        rates: ctx.paths.cache.join("rates.json"),
        history: ctx.paths.state.join("calc-history.json"),
    })
}

/// Seconds to wait after a failed currency fetch.
const FETCH_BACKOFF: i64 = 60;
static FETCH_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static FETCH_FAILED_AT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MIN);

/// Pure guard: a fetch may start when none runs and the last failure is past the backoff.
fn may_fetch(busy: bool, failed_at: i64, now: i64) -> bool {
    !busy && now.saturating_sub(failed_at) >= FETCH_BACKOFF
}

/// True when the caller won the right to fetch (at most one in flight).
fn fetch_begin(now: i64) -> bool {
    use std::sync::atomic::Ordering::SeqCst;
    if !may_fetch(FETCH_BUSY.load(SeqCst), FETCH_FAILED_AT.load(SeqCst), now) {
        return false;
    }
    FETCH_BUSY
        .compare_exchange(false, true, SeqCst, SeqCst)
        .is_ok()
}

fn fetch_end(ok: bool, now: i64) {
    use std::sync::atomic::Ordering::SeqCst;
    if !ok {
        FETCH_FAILED_AT.store(now, SeqCst);
    }
    FETCH_BUSY.store(false, SeqCst);
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Computed rows (math, percent, currency, time zone) copy through the mode so the result lands
/// in the history: id `convert:<kind>=<value>`, one `copy` action.
fn with_history_action(mut i: Item) -> Item {
    let kind = i.id.strip_prefix("convert:").unwrap_or("");
    if matches!(kind, "math" | "percent" | "currency" | "tz") {
        i.id = format!("{}={}", i.id, i.title);
        i.actions = vec![ItemAction {
            id: "copy".into(),
            title: "Copy".into(),
            ..Default::default()
        }];
    }
    i
}

impl Mode for Convert {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let text = q.text.trim();
        if text.is_empty() && !q.main {
            let rows: Vec<Item> = history::load(&self.history)
                .into_iter()
                .map(|e| Item {
                    section: Some("History".into()),
                    ..item("history", e.value, e.what)
                })
                .collect();
            return sink.items(rows);
        }
        let mut rows = conversion_items(&q.text, !q.main);
        let Some(cur) = currency::parse_query(text) else {
            return sink.items(rows.into_iter().map(with_history_action).collect());
        };
        let cache = currency::load(&self.rates);
        let mut with = rows.clone();
        with.extend(grouped(
            "Currency",
            currency::rows(&cur, cache.as_ref(), now()),
        ));
        if !currency::needs_fetch(cache.as_ref(), now()) {
            return sink.items(with.into_iter().map(with_history_action).collect());
        }
        // Cache missing or older than 12 h: answer now, refresh off-thread, answer again.
        if !fetch_begin(now()) {
            // A fetch is running or failed lately: answer from the cache only.
            return sink.items(with.into_iter().map(with_history_action).collect());
        }
        sink.more(with.into_iter().map(with_history_action).collect(), true);
        let path = self.rates.clone();
        std::thread::spawn(move || {
            let fresh = currency::fetch(now());
            fetch_end(fresh.is_some(), now());
            if let Some(r) = &fresh {
                currency::save(&path, r);
            }
            let r = fresh.or(cache);
            rows.extend(grouped("Currency", currency::rows(&cur, r.as_ref(), now())));
            sink.items(rows.into_iter().map(with_history_action).collect());
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some((kind, value)) = a.item.as_deref().and_then(|i| i.split_once('=')) else {
            return sink.done(None);
        };
        let mut list = history::load(&self.history);
        history::push(
            &mut list,
            history::Entry {
                value: value.to_string(),
                what: kind.trim_start_matches("convert:").to_string(),
            },
        );
        history::save(&self.history, &list);
        sink.effect(Effect::Copy {
            text: value.to_string(),
            keep: false,
            secret: false,
        });
        sink.done(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn currency_single_fetch_in_flight() {
        assert!(may_fetch(false, i64::MIN, 1000));
        assert!(!may_fetch(true, i64::MIN, 1000), "one already runs");
        assert!(!may_fetch(false, 1000, 1030), "inside the backoff");
        assert!(may_fetch(false, 1000, 1060), "backoff over");
    }
    use palette_core::modes::Answer;
    use palette_core::paths::{Env, Paths};
    use palette_core::proto::PluginMsg;

    pub(crate) fn values(q: &str, all: bool) -> Vec<String> {
        conversion_items(q, all)
            .into_iter()
            .map(|i| i.title)
            .collect()
    }

    pub(crate) fn groups(q: &str, all: bool) -> Vec<String> {
        let mut g: Vec<String> = Vec::new();
        for i in conversion_items(q, all) {
            let s = i.section.unwrap_or_default();
            if !g.contains(&s) {
                g.push(s);
            }
        }
        g
    }

    #[test]
    fn js_number_strings() {
        let t = [
            (0.3, "0.3"),
            (84.0, "84"),
            (-0.0, "0"),
            (1e21, "1e+21"),
            (1.5e-7, "1.5e-7"),
            (123456789012345680000.0, "123456789012345680000"),
            (0.000001, "0.000001"),
            (1e-7, "1e-7"),
            (-2.5, "-2.5"),
            (100.0, "100"),
            (f64::INFINITY, "Infinity"),
        ];
        for (v, s) in t {
            assert_eq!(js_num(v), s, "{v}");
        }
        assert_eq!(js_num(to_precision(0.1 + 0.2, 12)), "0.3");
        assert_eq!(js_num(to_precision(1.0 / 3.0, 12)), "0.333333333333");
        assert_eq!(formatted(3.106856), "3.1069");
        assert_eq!(formatted(16404.2), "16404");
        assert_eq!(formatted(0.000012345678), "0.000012346");
        assert_eq!(formatted(1.2345e25), "12345000000000000000000000");
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(-2.5), -2.0);
    }

    #[test]
    fn mode_contract() {
        let meta = ModeMeta {
            id: "convert".into(),
            ..Default::default()
        };
        let ctx = Ctx {
            meta,
            paths: Paths::from(&Env::default()),
            links: Default::default(),
        };
        let mut m = new(ctx);
        let (s, rx) = Sink::pair(3, "convert");
        let q = Query {
            id: 3,
            text: " 5 km ".into(),
            submit: false,
            main: true,
        };
        m.query(&q, s);
        let a: Vec<Answer> = rx.try_iter().collect();
        assert_eq!(a.len(), 1);
        let PluginMsg::Items { items, more, .. } = &a[0].msg else {
            panic!("items expected");
        };
        assert!(!more);
        assert_eq!(items[0].id, "convert:unit:mi");
        assert_eq!(items[0].copy.as_deref(), Some("3.1069 mi"));
        assert!(items[0].host_enter());
        // `>k` (not main) also reads a plain integer; the main search does not.
        let (s, rx) = Sink::pair(4, "convert");
        m.query(
            &Query {
                id: 4,
                text: "42".into(),
                submit: false,
                main: true,
            },
            s,
        );
        let PluginMsg::Items { items, .. } = rx.try_iter().next().unwrap().msg else {
            panic!()
        };
        assert!(items.is_empty());
        let (s, rx) = Sink::pair(5, "convert");
        m.query(
            &Query {
                id: 5,
                text: "42".into(),
                submit: false,
                main: false,
            },
            s,
        );
        let PluginMsg::Items { items, .. } = rx.try_iter().next().unwrap().msg else {
            panic!()
        };
        assert_eq!(items.len(), 3);
    }

    #[test]
    fn query_is_fast() {
        let qs = [
            "5 km",
            "#ff8800",
            "2 + 3 * 4",
            "0x1f",
            "1790208000",
            "user profileId",
            "10 cm to px",
            "hello world",
        ];
        let t = std::time::Instant::now();
        for _ in 0..50 {
            for q in qs {
                std::hint::black_box(conversion_items(q, true));
            }
        }
        let per = t.elapsed().as_secs_f64() * 1000.0 / (50.0 * qs.len() as f64);
        assert!(per < 2.0, "{per} ms per query");
    }
}

#[cfg(test)]
mod lane_d_tests {
    use super::*;
    use palette_core::modes::Answer;
    use palette_core::paths::{Env, Paths};
    use palette_core::proto::PluginMsg;

    fn mode(dir: &std::path::Path) -> Convert {
        let env = Env {
            state: Some(dir.join("state").to_string_lossy().into()),
            cache: Some(dir.join("cache").to_string_lossy().into()),
            ..Env::default()
        };
        let paths = Paths::from(&env);
        Convert {
            meta: ModeMeta::default(),
            rates: paths.cache.join("rates.json"),
            history: paths.state.join("calc-history.json"),
        }
    }

    fn ask(m: &mut Convert, text: &str, main: bool) -> Vec<PluginMsg> {
        let (sink, rx) = Sink::pair(1, "convert");
        m.query(
            &Query {
                id: 1,
                text: text.into(),
                main,
                ..Query::default()
            },
            sink,
        );
        rx.try_iter().map(|a: Answer| a.msg).collect()
    }

    #[test]
    fn equals_prefix_at_root() {
        assert_eq!(conversion_items("= 2+3*4", false)[0].title, "14");
        assert_eq!(conversion_items("=20% of 50", false)[0].title, "10");
        assert!(conversion_items("=hello", false).is_empty());
        assert!(conversion_items("=", false).is_empty());
    }

    #[test]
    fn rows_copy_through_the_mode_into_history() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(d.path());
        let PluginMsg::Items { items, .. } = &ask(&mut m, "2+3", true)[0] else {
            panic!()
        };
        assert_eq!(items[0].id, "convert:math=5");
        let (sink, rx) = Sink::pair(2, "convert");
        m.action(
            &ActionReq {
                id: 2,
                action: "copy".into(),
                item: Some(items[0].id.clone()),
                ..Default::default()
            },
            sink,
        );
        assert!(matches!(
            &rx.try_iter().next().unwrap().msg,
            PluginMsg::Effect { effect: Effect::Copy { text, .. }, .. } if text == "5"
        ));
        let PluginMsg::Items { items, .. } = &ask(&mut m, "", false)[0] else {
            panic!()
        };
        assert_eq!(items[0].title, "5");
        assert_eq!(items[0].section.as_deref(), Some("History"));
    }

    #[test]
    fn mode_answers_currency_from_a_fresh_cache() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(d.path());
        let r = currency::parse_rates(
            r#"{"base":"EUR","date":"2026-01-15","rates":{"USD":1.25}}"#,
            now(),
        )
        .unwrap();
        currency::save(&m.rates, &r);
        let msgs = ask(&mut m, "100 usd to eur", true);
        assert_eq!(msgs.len(), 1, "fresh cache: no refresh round");
        let PluginMsg::Items { items, more, .. } = &msgs[0] else {
            panic!()
        };
        assert!(!more && items.iter().any(|i| i.title == "80 EUR"));
    }
}
