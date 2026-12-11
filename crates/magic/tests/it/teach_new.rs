//! `magic teach new --from-help` against the fake CLI `tests/it/bin/faketool`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;

use tempfile::TempDir;

use crate::common::{code, err, out};

struct W {
    tmp: TempDir,
}

impl W {
    fn new() -> W {
        let w = W {
            tmp: tempfile::tempdir().unwrap(),
        };
        for d in ["home", "cwd", "config", "bin"] {
            fs::create_dir_all(w.tmp.path().join(d)).unwrap();
        }
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/bin/faketool");
        fs::copy(src, w.tmp.path().join("bin/faketool")).unwrap();
        w
    }

    fn log(&self) -> PathBuf {
        self.tmp.path().join("argv.log")
    }

    fn run(&self, args: &[&str]) -> Output {
        let t = self.tmp.path();
        let path = format!("{}:/usr/bin:/bin", t.join("bin").display());
        Command::new(env!("CARGO_BIN_EXE_magic"))
            .arg("teach")
            .args(args)
            .current_dir(t.join("cwd"))
            .env_clear()
            .env("HOME", t.join("home"))
            .env("XDG_CONFIG_HOME", t.join("config"))
            .env("PATH", path)
            .env("FAKETOOL_LOG", self.log())
            .output()
            .unwrap()
    }
}

#[test]
fn from_help_crawls_with_caps_and_writes_skeleton() {
    let w = W::new();
    let t0 = Instant::now();
    let o = w.run(&["new", "faketool", "--from-help", "--depth", "2"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    // slow is killed at 5 s; the crawl goes on afterwards (big, apps still run).
    assert!(t0.elapsed().as_secs() < 25, "{:?}", t0.elapsed());

    let log = fs::read_to_string(w.log()).unwrap();
    let argvs: Vec<&str> = log.lines().collect();
    assert_eq!(
        argvs,
        [
            "--help",
            "ok --help",
            "slow --help",
            "big --help",
            "apps --help"
        ]
    );
    assert!(argvs.iter().all(|a| a.ends_with("--help")));

    let path = out(&o);
    let want = w.tmp.path().join("config/magic/teach/docs/faketool.toml");
    assert_eq!(path, format!("{}\n", want.display()));
    let e = err(&o);
    assert!(e.contains("run: ") && e.contains("slow --help"), "{e}");
    assert!(e.contains("timed out"), "{e}");
    assert!(e.contains("fill the TODOs"), "{e}");

    let text = fs::read_to_string(&want).unwrap();
    let names: Vec<String> = text
        .lines()
        .filter_map(|l| {
            l.strip_prefix("name = \"")
                .map(|n| n.trim_end_matches('"').to_string())
        })
        .collect();
    assert_eq!(
        names,
        [
            "faketool",
            "ok",
            "slow",
            "big",
            "big early",
            "apps",
            "apps create",
            "apps list"
        ]
    );
    assert!(!text.contains("late"));
    assert!(!text.contains("help\"") && !text.contains("Bad"));

    // lint fails, and only on TODO.
    let l = w.run(&["lint", want.to_str().unwrap()]);
    assert_eq!(code(&l), 1);
    for line in err(&l).lines() {
        assert!(line.contains("TODO"), "{line}");
    }
}

#[test]
fn existing_doc_is_not_overwritten_and_missing_tool_fails() {
    let w = W::new();
    let doc = w.tmp.path().join("config/magic/teach/docs/faketool.toml");
    fs::create_dir_all(doc.parent().unwrap()).unwrap();
    fs::write(&doc, "keep").unwrap();
    let o = w.run(&["new", "faketool", "--from-help"]);
    assert_eq!(code(&o), 1);
    assert_eq!(out(&o), "");
    assert_eq!(fs::read_to_string(&doc).unwrap(), "keep");
    assert!(!w.log().exists(), "no process may start");

    let o = w.run(&["new", "nosuchtool", "--from-help"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("not found on PATH"), "{}", err(&o));
}

#[test]
fn from_openapi_writes_api_skeleton() {
    let w = W::new();
    let spec = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/teach/openapi/pets.json");
    let o = w.run(&["new", "pets", "--from-openapi", spec.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let path = PathBuf::from(out(&o).trim_end());
    assert_eq!(path, w.tmp.path().join("config/magic/teach/docs/pets.toml"));
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("kind = \"api\""), "{text}");
    assert!(text.contains("[[endpoint]]"), "{text}");
    // Existing doc: exit 1, untouched.
    let o = w.run(&["new", "pets", "--from-openapi", spec.to_str().unwrap()]);
    assert_eq!(code(&o), 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    // YAML input: exit 2 with the yq hint, nothing written.
    let yaml = w.tmp.path().join("api.yaml");
    fs::write(&yaml, "openapi: 3.0.0\n").unwrap();
    let o = w.run(&["new", "other", "--from-openapi", yaml.to_str().unwrap()]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("yq -o json"), "{}", err(&o));
    assert!(
        !w.tmp
            .path()
            .join("config/magic/teach/docs/other.toml")
            .exists()
    );
}
