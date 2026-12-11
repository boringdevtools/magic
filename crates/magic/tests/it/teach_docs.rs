//! `teach-docs/` (the seed marketplace): every doc lints clean and `teach-index.toml` is current.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

use crate::common::{code, err};

fn market() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../teach-docs")
}

fn docs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(market().join("docs"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    v.sort();
    v
}

fn teach(tmp: &Path, args: &[&str]) -> Output {
    for d in ["home", "config", "data", "state", "cache"] {
        fs::create_dir_all(tmp.join(d)).unwrap();
    }
    Command::new(env!("CARGO_BIN_EXE_magic"))
        .arg("teach")
        .args(args)
        .current_dir(tmp)
        .env_clear()
        .env("HOME", tmp.join("home"))
        .env("XDG_CONFIG_HOME", tmp.join("config"))
        .env("XDG_DATA_HOME", tmp.join("data"))
        .env("XDG_STATE_HOME", tmp.join("state"))
        .env("XDG_CACHE_HOME", tmp.join("cache"))
        .output()
        .unwrap()
}

#[test]
fn every_doc_lints_clean() {
    let t = TempDir::new().unwrap();
    let all = docs();
    assert!(all.len() >= 4, "{all:?}");
    for f in all {
        let o = teach(t.path(), &["lint", f.to_str().unwrap()]);
        assert_eq!(code(&o), 0, "{}: {}", f.display(), err(&o));
        assert_eq!(err(&o), "", "{}: warnings", f.display());
    }
}

#[test]
fn index_is_current() {
    let t = TempDir::new().unwrap();
    let copy = t.path().join("teach-docs");
    fs::create_dir_all(copy.join("docs")).unwrap();
    let committed = fs::read_to_string(market().join("teach-index.toml")).unwrap();
    fs::write(copy.join("teach-index.toml"), &committed).unwrap();
    for f in docs() {
        fs::copy(&f, copy.join("docs").join(f.file_name().unwrap())).unwrap();
    }
    let o = teach(t.path(), &["index", copy.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let fresh = fs::read_to_string(copy.join("teach-index.toml")).unwrap();
    assert_eq!(
        fresh, committed,
        "teach-docs/teach-index.toml is stale: run `magic teach index teach-docs`"
    );
}
