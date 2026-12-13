//! Release perf budgets for lane C (run with `cargo test --release -p palette-base --test perf
//! -- --ignored --nocapture`); `MAGIC_PALETTE_PERF_FACTOR` scales the limits (CI 3).

use std::time::Instant;

use palette_base::apps::Cache;

fn factor() -> f64 {
    std::env::var("MAGIC_PALETTE_PERF_FACTOR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0)
}

fn fixture(n: usize) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("applications");
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..n {
        let body = format!(
            "[Desktop Entry]\nType=Application\nName=App {i}\nComment=Does thing {i}\nExec=app{i} %U\nIcon=app{i}\nCategories=Utility;\nActions=a;\n[Desktop Action a]\nName=New\nExec=app{i} --new\n"
        );
        std::fs::write(dir.join(format!("app{i}.desktop")), body).unwrap();
    }
    t
}

#[test]
#[ignore = "release perf budget"]
fn perf_apps_cold_300() {
    let t = fixture(300);
    let mut c = Cache::new(vec![t.path().join("applications")], vec![]);
    let start = Instant::now();
    assert_eq!(c.get().len(), 300);
    let ms = start.elapsed().as_secs_f64() * 1e3;
    println!("apps cold 300: {ms:.2} ms");
    assert!(ms <= 30.0 * factor(), "{ms} ms");
}

#[test]
#[ignore = "release perf budget"]
fn perf_apps_warm_query() {
    let t = fixture(300);
    let mut c = Cache::new(vec![t.path().join("applications")], vec![]);
    c.get();
    let n = 200;
    let start = Instant::now();
    for _ in 0..n {
        assert_eq!(c.get().len(), 300);
    }
    let ms = start.elapsed().as_secs_f64() * 1e3 / n as f64;
    println!("apps warm get: {ms:.3} ms");
    assert!(ms <= 0.3 * factor(), "{ms} ms");
}

#[test]
#[ignore = "release perf budget"]
fn perf_emoji_query() {
    palette_base::emoji::search("smile");
    let n = 50;
    let start = Instant::now();
    for _ in 0..n {
        assert!(!palette_base::emoji::search("grinning").is_empty());
    }
    let ms = start.elapsed().as_secs_f64() * 1e3 / n as f64;
    println!("emoji query: {ms:.3} ms");
    assert!(ms <= 0.5 * factor(), "{ms} ms");
}

#[test]
#[ignore = "release perf run"]
fn perf_emoji_empty_query() {
    // `>s` answers every row: no O(n²) work, cold or warm (was ~12 ms per key).
    let start = Instant::now();
    let n = palette_base::emoji::search("").len();
    let first = start.elapsed().as_secs_f64() * 1e3;
    let start = Instant::now();
    assert_eq!(palette_base::emoji::search(" ").len(), n);
    let warm = start.elapsed().as_secs_f64() * 1e3;
    println!("emoji empty query: first {first:.3} ms, warm {warm:.3} ms ({n} rows)");
    assert!(first <= 6.0 * factor(), "{first} ms");
    assert!(warm <= 0.5 * factor(), "{warm} ms");
}
