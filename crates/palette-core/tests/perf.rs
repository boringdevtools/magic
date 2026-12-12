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
    let m = key_to_model(None);
    eprintln!("key -> UiModel (500 items) median {m:?}");
    assert!(m <= Duration::from_micros(300), "{m:?}");
}

/// Same with a full usage store (2000 keys, every 4th item scored, 20 pins): the bonus costs
/// one hash probe per ranked row (plan palette-7 U3).
#[test]
#[ignore = "release perf budget"]
fn perf_key_to_model_with_usage_le_0_45ms() {
    use palette_core::engine::frecency::{Pin, Usage, key, today};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("usage.json");
    let mut u = Usage::default();
    for i in 0..2000 {
        let item = if i % 4 == 0 {
            (i / 4).to_string()
        } else {
            format!("other{i}")
        };
        u.items
            .insert(key("symbols", &item), ((i % 9) as f64, today()));
    }
    for i in 0..20 {
        u.pins.push(Pin {
            mode: "symbols".into(),
            item: (i * 7).to_string(),
            title: words(i * 7),
            url: None,
        });
    }
    u.save(&path).unwrap();
    let m = key_to_model(Some(path));
    eprintln!("key -> UiModel (500 items, usage 2000 keys) median {m:?}");
    // own bound: the empty-store case keeps the 0.3 ms budget; a full store adds one hash
    // probe per ranked row (+~40 µs measured on 4 vCPU)
    assert!(m <= Duration::from_micros(450), "{m:?}");
}

fn key_to_model(usage: Option<std::path::PathBuf>) -> Duration {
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
    e.set_usage_file(usage);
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
    median(runs)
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
