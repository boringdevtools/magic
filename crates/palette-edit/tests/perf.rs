//! Release-mode budgets (plan section 6): `cargo test -p palette-edit --release -- --ignored`.
//! `MAGIC_PALETTE_PERF_FACTOR` scales the budgets (CI uses 3).

use palette_edit::{Cmd, Editor, Options};
use std::time::Instant;

fn factor() -> f64 {
    std::env::var("MAGIC_PALETTE_PERF_FACTOR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0)
}

/// ~400 kB of prose-like lines, some long enough to wrap.
fn big() -> String {
    let mut s = String::new();
    let mut i = 0;
    while s.len() < 400_000 {
        s.push_str(&format!(
            "line {i} the quick brown fox jumps over the lazy dog\n"
        ));
        if i % 7 == 0 {
            s.push_str(&"word ".repeat(40));
            s.push('\n');
        }
        i += 1;
    }
    s
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[test]
#[ignore = "release-mode budget"]
fn perf_keystroke_with_frame() {
    let text = big();
    let mut e = Editor::new(&text, Options::default());
    e.frame();
    let n = 300;
    let t = Instant::now();
    for i in 0..n {
        let c = match i % 3 {
            0 => Cmd::Insert("x".into()),
            1 => Cmd::Newline,
            _ => Cmd::Backspace,
        };
        e.command(c, i as u64);
        e.frame();
    }
    let per = ms(t) / n as f64;
    println!("keystroke+frame {per:.4} ms");
    assert!(per <= 0.2 * factor(), "{per} ms");
}

#[test]
#[ignore = "release-mode budget"]
fn perf_load_resize_text() {
    let text = big();
    let t = Instant::now();
    let mut e = Editor::new(&text, Options::default());
    e.frame();
    let load = ms(t);
    let t = Instant::now();
    e.command(Cmd::Resize { cols: 60, rows: 30 }, 0);
    e.frame();
    let resize = ms(t);
    let t = Instant::now();
    let _ = e.text();
    let get = ms(t);
    println!("load {load:.3} resize {resize:.3} text {get:.3} ms");
    for v in [load, resize, get] {
        assert!(v <= 5.0 * factor(), "{v} ms");
    }
}

#[test]
#[ignore = "release-mode budget"]
fn perf_undo_big_paste() {
    let text = big();
    let mut e = Editor::new("", Options::default());
    e.command(Cmd::Insert(text.clone()), 0);
    e.frame();
    let t = Instant::now();
    e.command(Cmd::Undo, 1);
    e.frame();
    let undo = ms(t);
    assert_eq!(e.text(), "");
    println!("undo paste {undo:.3} ms");
    assert!(undo <= 5.0 * factor(), "{undo} ms");
}
