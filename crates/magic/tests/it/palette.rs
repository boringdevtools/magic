//! Integration tests: the palette section of `magic doctor` (`query` lives in magic-palette).
//!
//! Owner: T1.8 (docs/plans/palette-3-plan.md).

use std::fs;
use std::process::{Command, Output};

use tempfile::TempDir;

use crate::common::out;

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
fn palette_doctor_section() {
    let tmp = tempfile::tempdir().unwrap();
    let o = magic(&tmp, &["doctor"]);
    let s = out(&o);
    assert!(s.contains("\npalette\n"), "{s}");
    assert!(s.contains("magic-palette"), "{s}");
}
