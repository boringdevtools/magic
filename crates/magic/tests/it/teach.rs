//! `magic teach` S1: show, list, lint, agent against fixture docs in a temp config dir.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

use crate::common::{code, err, out};

const AGENT: &str = "Before using an unfamiliar CLI or API, run \"magic teach <tool>\" once; exit 3 = no doc, use --help.\n";

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/teach")
        .join(rel)
}

struct W {
    tmp: TempDir,
}

impl W {
    fn new() -> W {
        let w = W {
            tmp: tempfile::tempdir().unwrap(),
        };
        for d in ["home", "cwd", "config", "data", "state", "cache"] {
            fs::create_dir_all(w.tmp.path().join(d)).unwrap();
        }
        w
    }

    fn cfg(&self) -> PathBuf {
        self.tmp.path().join("config")
    }

    fn doc_path(&self, name: &str) -> PathBuf {
        self.cfg().join(format!("magic/teach/docs/{name}.toml"))
    }

    fn overlay_path(&self, name: &str) -> PathBuf {
        self.cfg().join(format!("magic/teach/overlays/{name}.toml"))
    }

    fn put(&self, dest: PathBuf, text: &str) {
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(dest, text).unwrap();
    }

    fn install_fixtures(&self) {
        self.put(
            self.doc_path("auth0"),
            &fs::read_to_string(fixture("docs/auth0.toml")).unwrap(),
        );
        self.put(
            self.overlay_path("auth0"),
            &fs::read_to_string(fixture("overlays/auth0.toml")).unwrap(),
        );
    }

    fn cmd_for(&self, bin: &Path, args: &[&str]) -> Command {
        let t = self.tmp.path();
        let mut c = Command::new(bin);
        c.args(args)
            .current_dir(t.join("cwd"))
            .env_clear()
            .env("HOME", t.join("home"))
            .env("XDG_CONFIG_HOME", t.join("config"))
            .env("XDG_DATA_HOME", t.join("data"))
            .env("XDG_STATE_HOME", t.join("state"))
            .env("XDG_CACHE_HOME", t.join("cache"));
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd_for(
            Path::new(env!("CARGO_BIN_EXE_magic")),
            &[&["teach"], args].concat(),
        )
        .output()
        .unwrap()
    }
}

fn golden(name: &str) -> String {
    fs::read_to_string(fixture(name)).unwrap()
}

#[test]
fn show_matches_golden() {
    let w = W::new();
    w.install_fixtures();
    let o = w.run(&["auth0"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(err(&o), "");
    let page = out(&o).replace(w.cfg().to_str().unwrap(), "/cfg");
    assert_eq!(page, golden("auth0.page.txt"));
}

#[test]
fn show_local_market_ok_other_market_not_found() {
    let w = W::new();
    w.install_fixtures();
    assert_eq!(code(&w.run(&["auth0@local"])), 0);
    let o = w.run(&["auth0@acme"]);
    assert_eq!(code(&o), 3);
    assert_eq!(
        err(&o).lines().last(),
        Some("no teach doc for auth0: use auth0 --help")
    );
}

#[test]
fn unknown_tool_exit_3_with_near() {
    let w = W::new();
    w.install_fixtures();
    let o = w.run(&["auth1"]);
    assert_eq!(code(&o), 3);
    assert_eq!(out(&o), "");
    assert_eq!(
        err(&o),
        "near: auth0\nno teach doc for auth1: use auth1 --help\n"
    );
    let o = w.run(&["kubectl"]);
    assert_eq!(code(&o), 3);
    assert_eq!(err(&o), "no teach doc for kubectl: use kubectl --help\n");
}

#[test]
fn bad_doc_exit_1() {
    let w = W::new();
    w.put(
        w.doc_path("demo"),
        &fs::read_to_string(fixture("bad/todo.toml")).unwrap(),
    );
    let o = w.run(&["demo"]);
    assert_eq!(code(&o), 1);
    assert_eq!(out(&o), "");
    assert!(err(&o).contains(": error: "), "{}", err(&o));
}

#[test]
fn bad_overlay_exit_1_names_key_not_value() {
    let w = W::new();
    w.install_fixtures();
    w.put(
        w.overlay_path("auth0"),
        "[vars]\nclient_secret = \"hunter2hunter2\"\n",
    );
    let o = w.run(&["auth0"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("client_secret"), "{}", err(&o));
    assert!(!err(&o).contains("hunter2"));
    assert_eq!(out(&o), "");
}

#[test]
fn overlay_warning_goes_to_stderr() {
    let w = W::new();
    w.install_fixtures();
    w.put(w.overlay_path("auth0"), "bogus = 1\n");
    let o = w.run(&["auth0"]);
    assert_eq!(code(&o), 0);
    assert!(err(&o).contains("warning"), "{}", err(&o));
    assert!(out(&o).contains("MISSING"));
}

#[test]
fn sections() {
    let w = W::new();
    w.install_fixtures();
    let o = w.run(&["auth0", "--section", "gotchas"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let s = out(&o);
    assert!(s.starts_with("# auth0 (cli)"));
    assert!(s.contains("## Gotchas"));
    assert!(!s.contains("## Auth"));
    assert!(!s.contains("## Local values"));
    let o = w.run(&["auth0", "--section=commands"]);
    assert!(out(&o).contains("## Commands"));
    // empty section = header only
    let o = w.run(&["auth0", "--section", "tasks"]);
    assert_eq!(code(&o), 0);
    assert!(out(&o).contains("## Tasks"));
    // wrong kind
    let o = w.run(&["auth0", "--section", "endpoints"]);
    assert_eq!(code(&o), 2);
    assert_eq!(out(&o), "");
    let o = w.run(&["auth0", "--section", "nope"]);
    assert_eq!(code(&o), 2);
    // api doc: commands refused, endpoints fine
    w.put(
        w.doc_path("httpbin"),
        &fs::read_to_string(fixture("docs/httpbin.toml")).unwrap(),
    );
    assert_eq!(code(&w.run(&["httpbin", "--section", "commands"])), 2);
    let o = w.run(&["httpbin", "--section", "endpoints"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("## Endpoints"));
}

#[test]
fn httpbin_matches_golden() {
    let w = W::new();
    w.put(
        w.doc_path("httpbin"),
        &fs::read_to_string(fixture("docs/httpbin.toml")).unwrap(),
    );
    w.put(
        w.overlay_path("httpbin"),
        "[vars]\ntoken = { env = \"HTTPBIN_TOKEN\" }\n",
    );
    let o = w.run(&["httpbin"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let page = out(&o).replace(w.cfg().to_str().unwrap(), "/cfg");
    assert_eq!(page, golden("httpbin.page.txt"));
}

#[test]
fn list_sorted() {
    let w = W::new();
    assert_eq!(out(&w.run(&["list"])), "");
    w.install_fixtures();
    w.put(
        w.doc_path("httpbin"),
        &fs::read_to_string(fixture("docs/httpbin.toml")).unwrap(),
    );
    let o = w.run(&["list"]);
    assert_eq!(code(&o), 0);
    let s = out(&o);
    let lines: Vec<&str> = s.lines().collect();
    assert_eq!(lines.len(), 2, "{s}");
    assert_eq!(lines[0], "auth0\tlocal\tAuth0 tenant management CLI");
    assert!(lines[1].starts_with("httpbin\tlocal\t"));
}

#[test]
fn lint_all_and_file() {
    let w = W::new();
    w.install_fixtures();
    let o = w.run(&["lint"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "");
    // a bad doc and an overlay of a missing doc
    w.put(
        w.doc_path("demo"),
        &fs::read_to_string(fixture("bad/todo.toml")).unwrap(),
    );
    w.put(w.overlay_path("ghost"), "[vars]\n");
    let o = w.run(&["lint"]);
    assert_eq!(code(&o), 1);
    let e = err(&o);
    assert!(
        e.contains(&format!("{}: error: ", w.doc_path("demo").display())),
        "{e}"
    );
    assert!(
        e.contains(&format!("{}: error: ", w.overlay_path("ghost").display())),
        "{e}"
    );
    // explicit file
    let f = w.doc_path("auth0");
    assert_eq!(code(&w.run(&["lint", f.to_str().unwrap()])), 0);
    let o = w.run(&["lint", w.doc_path("demo").to_str().unwrap()]);
    assert_eq!(code(&o), 1);
    let o = w.run(&["lint", "/nonexistent/x.toml"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("error: no such file"));
}

#[test]
fn lint_prints_warnings_exit_0() {
    let w = W::new();
    w.put(
        w.doc_path("demo"),
        &fs::read_to_string(fixture("bad/unknown_key.toml")).unwrap(),
    );
    let o = w.run(&["lint"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains(": warning: "), "{}", err(&o));
}

#[test]
fn agent_line() {
    let w = W::new();
    let o = w.run(&["agent"]);
    assert_eq!(code(&o), 0);
    assert_eq!(out(&o), AGENT);
    assert_eq!(err(&o), "");
}

#[test]
fn help_and_usage() {
    let w = W::new();
    for flag in ["-h", "--help"] {
        let o = w.run(&[flag]);
        assert_eq!(code(&o), 0);
        assert!(out(&o).starts_with("usage: magic teach"));
        assert_eq!(err(&o), "");
    }
    let o = w.run(&[]);
    assert_eq!(code(&o), 2);
    assert_eq!(out(&o), "");
    assert!(err(&o).starts_with("usage: magic teach"));
    for bad in [
        &["--bogus"][..],
        &["auth0", "--bogus"],
        &["marketplace", "nope"],
        &["lint", "a", "b"],
    ] {
        let o = w.run(bad);
        assert_eq!(code(&o), 2, "{bad:?}");
        assert_eq!(out(&o), "");
    }
}

#[test]
fn later_slices_not_available() {
    let w = W::new();
    for args in [
        &["search", "x"][..],
        &["install", "x"],
        &["index"],
        &["new", "x", "--from-help"],
    ] {
        let o = w.run(args);
        assert_eq!(code(&o), 1, "{args:?}");
        assert!(
            err(&o).contains("not available in this version"),
            "{}",
            err(&o)
        );
    }
}

#[test]
fn tch_argv0() {
    let w = W::new();
    w.install_fixtures();
    let bin = w.tmp.path().join("tch");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_magic"), &bin).unwrap();
    let o = w.cmd_for(&bin, &["auth0"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let page = out(&o).replace(w.cfg().to_str().unwrap(), "/cfg");
    assert_eq!(page, golden("auth0.page.txt"));
    let o = w.cmd_for(&bin, &["agent"]).output().unwrap();
    assert_eq!(out(&o), AGENT);
}

#[test]
fn overlay_mode_kept_after_show() {
    let w = W::new();
    w.install_fixtures();
    let p = w.overlay_path("auth0");
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(code(&w.run(&["auth0"])), 0);
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

const PROJECT: &str =
    "[vars]\ntenant = \"proj.eu.auth0.com\"\n[[gotcha]]\ntext = \"Project gotcha.\"\n";

/// Writes a project overlay under `cwd` (with a `.git` dir) and returns its canonical path.
fn project_overlay(w: &W) -> PathBuf {
    let cwd = w.tmp.path().join("cwd");
    fs::create_dir_all(cwd.join(".git")).unwrap();
    let p = cwd.join(".magic/teach/auth0.toml");
    w.put(p.clone(), PROJECT);
    fs::canonicalize(p).unwrap()
}

fn sha256(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

#[test]
fn untrusted_project_overlay_ignored() {
    let w = W::new();
    w.install_fixtures();
    let p = project_overlay(&w);
    let o = w.run(&["auth0"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let s = out(&o);
    let line4 = format!(
        "project overlay ignored (not trusted): {}; a human runs \"magic teach trust\"",
        p.display()
    );
    assert_eq!(s.lines().nth(3), Some(line4.as_str()), "{s}");
    assert!(s.contains("| overlay: user\n"));
    assert!(!s.contains("Project gotcha"));
    assert!(s.contains("- tenant = acme.eu.auth0.com (user)"));
}

#[test]
fn trusted_project_overlay_merged() {
    let w = W::new();
    w.install_fixtures();
    let p = project_overlay(&w);
    let toml = format!(
        "schema = 1\n[[trusted]]\npath = \"{}\"\nsha256 = \"{}\"\n",
        p.display(),
        sha256(PROJECT.as_bytes())
    );
    w.put(w.tmp.path().join("state/magic/teach/trust.toml"), &toml);
    let o = w.run(&["auth0"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let s = out(&o);
    assert!(s.contains("| overlay: user, project\n"), "{s}");
    assert!(s.contains("- tenant = proj.eu.auth0.com (project)"), "{s}");
    assert!(s.contains("--domain proj.eu.auth0.com"), "{s}");
    assert!(s.contains("- (project) Project gotcha.\n"), "{s}");
    assert!(!s.contains("not trusted"));
    // A changed file is untrusted again.
    fs::write(&p, PROJECT.replace("Project", "Changed")).unwrap();
    let s = out(&w.run(&["auth0"]));
    assert!(s.contains("project overlay ignored (not trusted)"), "{s}");
    assert!(!s.contains("Changed gotcha"));
}

#[test]
fn trust_without_tty_exit_1() {
    let w = W::new();
    w.install_fixtures();
    project_overlay(&w);
    let o = w.run(&["trust"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(!w.tmp.path().join("state/magic/teach/trust.toml").exists());
}

#[test]
fn show_lints_secret_default() {
    let w = W::new();
    let doc = fs::read_to_string(fixture("docs/auth0.toml"))
        .unwrap()
        .replace("secret = true", "secret = true\ndefault = \"x\"");
    w.put(w.doc_path("auth0"), &doc);
    let o = w.run(&["auth0"]);
    assert_eq!(code(&o), 1);
    assert!(out(&o).is_empty());
    assert!(
        err(&o).contains("secret var must not have a default"),
        "{}",
        err(&o)
    );
}
