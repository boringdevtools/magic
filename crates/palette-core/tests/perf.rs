//! Release perf tests (plan section 8), `--ignored`:
//! `cargo nextest run -p palette-core --release --run-ignored only -E 'binary(perf)'`.
//!
//! Owner: T1.1 (creates), T5.2 (extends).

use std::time::{Duration, Instant};

use palette_core::engine::rank::Ranker;
use palette_core::engine::state::Engine;
use palette_core::modes::{Mode, ModeMeta, Query, Sink};
use palette_core::proto::Item;

fn words(i: usize) -> String {
    const W: &[&str] = &[
        "alpha", "bravo", "commit", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet",
        "kilo", "lima", "mike", "november", "oscar", "papa",
    ];
    format!(
        "{} {} {} #{i}",
        W[i % 16],
        W[(i / 16) % 16],
        W[(i / 256) % 16]
    )
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

#[test]
#[ignore = "release perf budget"]
fn perf_fuzzy_10k_le_2ms() {
    let cands: Vec<String> = (0..10_000).map(words).collect();
    let refs: Vec<&str> = cands.iter().map(String::as_str).collect();
    let mut r = Ranker::default();
    let mut runs = Vec::new();
    for q in ["cmt", "alpha", "kl nov", "zzz", "pap os"]
        .iter()
        .cycle()
        .take(50)
    {
        let t = Instant::now();
        let hits = r.fuzzy(&refs, q);
        runs.push(t.elapsed());
        std::hint::black_box(hits);
    }
    let m = median(runs);
    eprintln!("fuzzy 10k median {m:?}");
    assert!(m <= Duration::from_millis(2), "{m:?}");
}

struct Static(ModeMeta, Vec<Item>);

impl Mode for Static {
    fn meta(&self) -> &ModeMeta {
        &self.0
    }
    fn query(&mut self, _q: &Query, sink: Sink) {
        sink.items(self.1.clone());
    }
}

#[test]
#[ignore = "release perf budget"]
fn perf_key_to_model_le_0_3ms() {
    let items: Vec<Item> = (0..500)
        .map(|i| Item {
            subtitle: Some(format!("subtitle {i}")),
            ..Item::new(i.to_string(), words(i))
        })
        .collect();
    let meta = ModeMeta {
        id: "symbols".into(),
        prefix: "s".into(),
        title: "Symbols".into(),
        ..ModeMeta::default()
    };
    let mut e = Engine::new(vec![Box::new(Static(meta, items))], None);
    e.show();
    e.insert(">s");
    let mut runs = Vec::new();
    for c in "commit delta".chars().cycle().take(200) {
        let t = Instant::now();
        if c == ' ' {
            e.set_text("");
        } else {
            e.insert(&c.to_string());
        }
        let m = e.model();
        runs.push(t.elapsed());
        std::hint::black_box(m);
    }
    let m = median(runs);
    eprintln!("key -> UiModel (500 items) median {m:?}");
    assert!(m <= Duration::from_micros(300), "{m:?}");
}

#[test]
#[ignore = "release perf budget"]
fn perf_root_2k_rows() {
    use palette_core::engine::rank::bonus;
    use palette_core::engine::root::{self, Cand};
    let titles: Vec<String> = (0..2_000).map(words).collect();
    let cands: Vec<Cand> = titles
        .iter()
        .enumerate()
        .map(|(i, t)| Cand {
            title: t,
            bonus: bonus((i % 7) as f64),
            max_tier: if i % 2 == 0 {
                root::SUBSTRING
            } else {
                root::FUZZY
            },
        })
        .collect();
    let mut r = Ranker::default();
    let mut runs = Vec::new();
    for q in ["cmt", "alpha", "kl nov", "zzz", "pap os"]
        .iter()
        .cycle()
        .take(50)
    {
        let t = Instant::now();
        let hits = root::rank(&mut r, &cands, q);
        runs.push(t.elapsed());
        std::hint::black_box(hits);
    }
    let m = median(runs);
    eprintln!("root 2k median {m:?}");
    assert!(m <= Duration::from_micros(500), "{m:?}");
}
