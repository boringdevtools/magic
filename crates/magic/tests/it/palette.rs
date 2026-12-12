//! Integration tests: `magic palette query`, the palette section of `magic doctor`.
//!
//! Owner: T1.8 (docs/plans/palette-3-plan.md).

use std::fs;
use std::process::{Command, Output};

use tempfile::TempDir;

use crate::common::{code, err, out};

fn magic(tmp: &TempDir, args: &[&str]) -> Output {
    let p = tmp.path();
    for d in ["home", "config", "data", "state", "cache"] {
        fs::create_dir_all(p.join(d)).unwrap();
    }
    Command::new(env!("CARGO_BIN_EXE_magic"))
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", p.join("home"))
        .env("XDG_CONFIG_HOME", p.join("config"))
        .env("XDG_DATA_HOME", p.join("data"))
        .env("XDG_STATE_HOME", p.join("state"))
        .env("XDG_CACHE_HOME", p.join("cache"))
        .output()
        .unwrap()
}

#[test]
fn palette_query_json_is_a_row_array() {
    let tmp = tempfile::tempdir().unwrap();
    let o = magic(&tmp, &["palette", "query", "--json", "hello world"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    let rows = v.as_array().unwrap();
    for r in rows {
        assert!(r["title"].is_string(), "{r}");
    }
    // the plain form prints the same rows without JSON
    let o = magic(&tmp, &["pal", "query", "--mode", "search", "hello"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!out(&o).starts_with('['));
}

#[test]
fn palette_query_mode_errors_are_usage() {
    let tmp = tempfile::tempdir().unwrap();
    let o = magic(&tmp, &["palette", "query", "--mode", "nope", "x"]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("unknown mode \"nope\""), "{}", err(&o));
    let o = magic(&tmp, &["palette", "query", "--mode", "runner", "x"]);
    assert_eq!(code(&o), 2);
}

#[test]
fn palette_query_bad_settings_warn_and_use_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("config/magic/palette")).unwrap();
    fs::write(
        tmp.path().join("config/magic/palette/palette.toml"),
        "this is = = not toml",
    )
    .unwrap();
    let o = magic(&tmp, &["palette", "query", "--json", "x"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("using defaults"), "{}", err(&o));
}

#[test]
fn palette_doctor_section() {
    let tmp = tempfile::tempdir().unwrap();
    let o = magic(&tmp, &["doctor"]);
    let s = out(&o);
    assert!(s.contains("\npalette\n"), "{s}");
    assert!(s.contains("magic-palette"), "{s}");
}
