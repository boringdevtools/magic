//! Integration tests: palette marketplace and plugins (`magic palette marketplace|plugin ...`)
//! against local bare repos, fake XDG dirs and `MAGIC_TEACH_ALLOW_FILE=1`.
//!
//! Owner: T3.2 (docs/plans/palette-3-plan.md).

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use palette_core::host::hash::dir_sha256;
use tempfile::TempDir;

use crate::common::{code, err, out};

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", err(&o));
    out(&o)
}

const LINKY: &str = r#"schema = 1
protocol = 1
name = "linky"
version = "0.1.0"
summary = "Example link modes"
runtime = "declarative"

[permissions]
net = ["example.com"]

[[mode]]
id = "ex"
prefix = "ex"
title = "Example"
url = "https://example.com/?q={query}"
"#;

/// Exec plugin: `./run.sh` would touch a marker file if anything ever ran it.
fn execy(marker: &Path, version: &str) -> String {
    format!(
        r#"schema = 1
protocol = 1
name = "execy"
version = "{version}"
summary = "Exec plugin that must never run at install"
runtime = "exec"
exec = ["./run.sh"]

[permissions]
net = ["api.example.com"]
run = ["xdg-open"]
secrets = ["token"]
listen = "127.0.0.1"
fs = ["$XDG_DATA_HOME/execy"]

[[mode]]
id = "ey"
prefix = "ey"
title = "Exec"

[cli]
commands = ["greet"]
"#,
    ) + &format!("# marker {}\n", marker.display())
}

fn clash(name: &str, prefix: &str) -> String {
    format!(
        r#"schema = 1
protocol = 1
name = "{name}"
version = "0.1.0"
summary = "Prefix {prefix}"
runtime = "declarative"

[[mode]]
id = "m"
prefix = "{prefix}"
title = "M"
url = "https://example.com/?q={{query}}"
"#
    )
}

const RUNNER: &str = r#"schema = 1
protocol = 1
name = "runner"
version = "0.1.0"
summary = "Tiny sh plugin for plugin run"
runtime = "exec"
exec = ["sh", "main.sh"]

[cli]
commands = ["hello"]
"#;

/// Reads `hello`, answers `ready`, records hello + cli lines in `$OUT`, relays output, asks for
/// an effect, then ends with done code 3 when the effect was refused.
const RUNNER_SH: &str = r#"read -r hello
printf '%s\n' '{"type":"ready","v":1}'
read -r cli
printf '%s\n%s\n' "$hello" "$cli" > "$OUT"
printf '%s\n' '{"type":"cli_out","id":1,"stream":"out","text":"hi out\n"}'
printf '%s\n' '{"type":"cli_out","id":1,"stream":"err","text":"hi err\n"}'
printf '%s\n' '{"type":"effect","do":"notify","rid":"r1","title":"t","body":"b"}'
read -r res
case "$res" in
  *'"ok":false'*'not supported in plugin run'*) code=3 ;;
  *) code=9 ;;
esac
printf '{"type":"done","id":1,"code":%s}\n' "$code"
read -r bye
echo "$bye" >> "$OUT"
"#;

struct M {
    tmp: TempDir,
}

impl M {
    fn new() -> M {
        let m = M {
            tmp: tempfile::tempdir().unwrap(),
        };
        for d in ["home", "cwd", "config", "data", "state", "cache", "work"] {
            fs::create_dir_all(m.p(d)).unwrap();
        }
        git(&m.p("work"), &["init", "-q", "-b", "main"]);
        let bare = m.p("bare.git");
        fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        git(
            &m.p("work"),
            &["remote", "add", "origin", bare.to_str().unwrap()],
        );
        m.plugin("linky", &[("plugin.toml", LINKY)]);
        m.plugin("execy", &[("plugin.toml", &execy(&m.marker(), "0.1.0"))]);
        m.write_file(
            "plugins/execy/run.sh",
            &format!("touch '{}'\n", m.marker().display()),
        );
        fs::set_permissions(
            m.p("work/plugins/execy/run.sh"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        m
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.tmp.path().join(rel)
    }

    fn marker(&self) -> PathBuf {
        self.p("MARKER")
    }

    fn url(&self) -> String {
        self.p("bare.git").to_str().unwrap().to_string()
    }

    fn write_file(&self, rel: &str, text: &str) {
        let f = self.p("work").join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    }

    fn plugin(&self, name: &str, files: &[(&str, &str)]) {
        for (f, t) in files {
            self.write_file(&format!("plugins/{name}/{f}"), t);
        }
    }

    /// Write `palette-index.toml` for every `plugins/*`, commit, push; returns the commit.
    fn publish(&self) -> String {
        let w = self.p("work");
        let mut idx = String::from("schema = 1\nname = \"acme\"\n");
        let mut dirs: Vec<_> = fs::read_dir(w.join("plugins"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        dirs.sort();
        for d in dirs {
            let name = d.file_name().unwrap().to_str().unwrap().to_string();
            let text = fs::read_to_string(d.join("plugin.toml")).unwrap();
            let man = palette_core::manifest::parse(&text).unwrap();
            let runtime = format!("{:?}", man.runtime).to_lowercase();
            idx += &format!(
                "\n[[plugin]]\nname = \"{name}\"\npath = \"plugins/{name}\"\nruntime = \"{runtime}\"\nsummary = \"{}\"\nversion = \"{}\"\nsha256 = \"{}\"\n",
                man.summary,
                man.version,
                dir_sha256(&d).unwrap()
            );
        }
        fs::write(w.join("palette-index.toml"), idx).unwrap();
        git(&w, &["add", "-A"]);
        git(&w, &["commit", "-q", "-m", "x"]);
        git(&w, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
        git(&w, &["rev-parse", "HEAD"]).trim().to_string()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_env(args, &[])
    }

    fn run_env(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.arg("palette")
            .args(args)
            .current_dir(self.p("cwd"))
            .env_clear()
            .env("HOME", self.p("home"))
            .env("XDG_CONFIG_HOME", self.p("config"))
            .env("XDG_DATA_HOME", self.p("data"))
            .env("XDG_STATE_HOME", self.p("state"))
            .env("XDG_CACHE_HOME", self.p("cache"))
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("MAGIC_TEACH_ALLOW_FILE", "1")
            .env("MAGIC_PALETTE_DEFAULT_URL", self.p("no-default.git"));
        for (k, v) in env {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> Output {
        let o = self.run(args);
        assert_eq!(code(&o), 0, "{args:?}: {}", err(&o));
        o
    }

    fn add_market(&self) {
        let url = self.url();
        self.ok(&["marketplace", "add", &url, "--yes"]);
    }

    fn settings(&self) -> String {
        fs::read_to_string(self.p("config/magic/palette/palette.toml")).unwrap_or_default()
    }

    fn lock(&self) -> String {
        fs::read_to_string(self.p("data/magic/palette/lock.toml")).unwrap_or_default()
    }

    fn installed(&self, market: &str, name: &str) -> PathBuf {
        self.p(&format!("data/magic/palette/plugins/{market}/{name}"))
    }

    /// Publish and install `name` from the market named after the bare repo (`bare`).
    fn install(&self, name: &str) {
        let spec = format!("{name}@bare");
        self.ok(&["plugin", "install", &spec, "--yes"]);
    }
}

#[test]
fn marketplace_add_list_remove() {
    let m = M::new();
    let sha = m.publish();
    // keep unrelated settings keys
    fs::create_dir_all(m.p("config/magic/palette")).unwrap();
    fs::write(
        m.p("config/magic/palette/palette.toml"),
        "theme = \"dark\"\n[plugins]\nenabled = [\"x\"]\n",
    )
    .unwrap();
    let url = m.url();
    let o = m.ok(&["marketplace", "add", &url, "--yes"]);
    assert_eq!(out(&o), "");
    let e = err(&o);
    assert!(e.contains(&sha) && e.contains("linky"), "{e}");
    let s = m.settings();
    assert!(s.contains("theme") && s.contains("name = \"bare\""), "{s}");
    assert!(s.contains("enabled = [\"x\"]"), "{s}");
    // twice = error
    let o = m.run(&["marketplace", "add", &url, "--yes"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    let o = m.ok(&["marketplace", "list"]);
    let l = out(&o);
    assert!(l.contains("bare\t") && l.contains("default\t"), "{l}");
    m.ok(&["marketplace", "remove", "bare"]);
    assert!(!m.settings().contains("bare"));
    assert!(m.settings().contains("theme"));
    assert!(!m.p("cache/magic/palette/src/bare").exists());
    // default -> default = false, keeps the rest
    m.ok(&["marketplace", "remove", "default"]);
    let s = m.settings();
    assert!(s.contains("default = false") && s.contains("theme"), "{s}");
    assert!(!out(&m.ok(&["marketplace", "list"])).contains("default"));
    let o = m.run(&["marketplace", "remove", "nope"]);
    assert_eq!(code(&o), 1);
}

#[test]
fn marketplace_add_needs_consent_and_file_urls_need_opt_in() {
    let m = M::new();
    m.publish();
    let url = m.url();
    let o = m.run(&["marketplace", "add", &url]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("--yes"), "{}", err(&o));
    assert_eq!(m.settings(), "");
    let o = m.run_env(
        &["marketplace", "add", &url, "--yes"],
        &[("MAGIC_TEACH_ALLOW_FILE", "0")],
    );
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert_eq!(m.settings(), "");
}

#[test]
fn default_market_via_env_url() {
    let m = M::new();
    let sha = m.publish();
    let url = m.url();
    let env = [("MAGIC_PALETTE_DEFAULT_URL", url.as_str())];
    let o = m.run_env(&["plugin", "install", "linky", "--yes"], &env);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let lock = m.lock();
    assert!(
        lock.contains("linky@default") && lock.contains(&sha),
        "{lock}"
    );
    assert!(m.installed("default", "linky").join("plugin.toml").exists());
}

#[test]
fn install_consent_lock_and_nothing_runs() {
    let m = M::new();
    let sha = m.publish();
    m.add_market();
    let o = m.ok(&["plugin", "install", "execy@bare", "--yes"]);
    assert_eq!(out(&o), "");
    let e = err(&o);
    for want in [
        "execy@bare",
        "0.1.0",
        "Exec plugin that must never run at install",
        "exec",
        "./run.sh",
        "api.example.com",
        "xdg-open",
        "token",
        "127.0.0.1",
        "$XDG_DATA_HOME/execy",
        "ey",
        &sha,
        &m.url(),
        "magic palette plugin enable execy",
    ] {
        assert!(e.contains(want), "missing {want:?} in\n{e}");
    }
    let hash = dir_sha256(&m.installed("bare", "execy")).unwrap();
    assert!(e.contains(&hash), "{e}");
    assert!(!m.marker().exists(), "install ran the plugin");
    assert!(m.installed("bare", "execy").join("run.sh").exists());
    let lock = m.lock();
    assert!(lock.contains("execy@bare") && lock.contains(&sha), "{lock}");
    assert!(lock.contains(&hash) && lock.contains(&m.url()), "{lock}");
    // installed = disabled
    assert!(!m.settings().contains("execy"));
    let l = out(&m.ok(&["plugin", "list"]));
    assert_eq!(l.trim(), "execy\tbare\t0.1.0\tdisabled\tok");
    // again = already installed
    let o = m.ok(&["plugin", "install", "execy", "--yes"]);
    assert!(err(&o).contains("already installed"), "{}", err(&o));
}

#[test]
fn bundled_consent_names_the_binary() {
    let m = M::new();
    m.plugin(
        "bund",
        &[(
            "plugin.toml",
            "schema = 1\nprotocol = 1\nname = \"bund\"\nversion = \"1.0.0\"\nsummary = \"b\"\nruntime = \"bundled\"\n",
        )],
    );
    m.publish();
    m.add_market();
    let o = m.ok(&["plugin", "install", "bund", "--yes"]);
    assert!(
        err(&o).contains("magic-palette --plugin bund"),
        "{}",
        err(&o)
    );
}

#[test]
fn install_without_tty_or_yes_writes_nothing() {
    let m = M::new();
    m.publish();
    m.add_market();
    let o = m.run(&["plugin", "install", "linky@bare"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("--yes"), "{}", err(&o));
    assert!(err(&o).contains("linky@bare"), "consent text still shown");
    assert!(!m.lock().contains("[plugin."), "{}", m.lock());
    assert!(!m.installed("bare", "linky").exists());
    let o = m.run(&["plugin", "install", "nope@bare", "--yes"]);
    assert_eq!(code(&o), 3, "{}", err(&o));
}

#[test]
fn install_refuses_sha_mismatch_and_bad_manifests() {
    let m = M::new();
    m.publish();
    m.add_market();
    // change a file after the index was written, republish only the files
    m.write_file("plugins/linky/extra.txt", "x");
    let w = m.p("work");
    git(&w, &["add", "-A"]);
    git(&w, &["commit", "-q", "-m", "y"]);
    git(&w, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    let o = m.run(&["plugin", "install", "linky@bare", "--yes"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(!m.lock().contains("[plugin."), "{}", m.lock());
    // a manifest that does not lint, correct sha
    m.plugin(
        "linky",
        &[(
            "plugin.toml",
            &LINKY.replace("example.com\"]", "https://x\"]"),
        )],
    );
    m.publish();
    let o = m.run(&["plugin", "install", "linky@bare", "--yes"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("permissions.net"), "{}", err(&o));
    assert!(!m.installed("bare", "linky").exists());
}

#[test]
fn update_shows_diff_and_never_auto_applies() {
    let m = M::new();
    m.publish();
    m.add_market();
    m.install("execy");
    let o = m.ok(&["plugin", "update", "execy"]);
    assert!(err(&o).contains("up to date"), "{}", err(&o));
    // new version upstream
    m.plugin("execy", &[("plugin.toml", &execy(&m.marker(), "0.2.0"))]);
    let sha2 = m.publish();
    // no tty, no --yes: diff shown, nothing applied
    let o = m.run(&["plugin", "update", "execy"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    let e = err(&o);
    assert!(e.contains("-version = \"0.1.0\""), "{e}");
    assert!(e.contains("+version = \"0.2.0\""), "{e}");
    assert!(
        fs::read_to_string(m.installed("bare", "execy").join("plugin.toml"))
            .unwrap()
            .contains("0.1.0")
    );
    assert!(!m.lock().contains(&sha2));
    // --yes applies
    let o = m.ok(&["plugin", "update", "--yes"]);
    assert!(err(&o).contains("updated execy@bare"), "{}", err(&o));
    assert!(m.lock().contains(&sha2));
    assert!(
        out(&m.ok(&["plugin", "list"])).contains("0.2.0"),
        "list shows the new version"
    );
    assert!(!m.marker().exists());
}

#[test]
fn enable_disable_remove_and_prefix_clashes() {
    let m = M::new();
    m.plugin("clash-s", &[("plugin.toml", &clash("clash-s", "s"))]);
    m.plugin("exdup", &[("plugin.toml", &clash("exdup", "ex"))]);
    m.publish();
    m.add_market();
    for n in ["linky", "clash-s", "exdup", "execy"] {
        m.install(n);
    }
    // not installed
    let o = m.run(&["plugin", "enable", "ghost"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    // built-in clash
    let o = m.run(&["plugin", "enable", "clash-s"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(
        err(&o).contains("built-in") && err(&o).contains("\"s\""),
        "{}",
        err(&o)
    );
    assert!(!m.settings().contains("clash-s"));
    // ok, then clash with an enabled plugin
    m.ok(&["plugin", "enable", "linky"]);
    assert!(m.settings().contains("linky"), "{}", m.settings());
    let o = m.run(&["plugin", "enable", "exdup"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("linky"), "{}", err(&o));
    // enabling twice is fine and not duplicated
    m.ok(&["plugin", "enable", "linky"]);
    assert_eq!(m.settings().matches("linky").count(), 1, "{}", m.settings());
    m.ok(&["plugin", "enable", "execy"]);
    let l = out(&m.ok(&["plugin", "list"]));
    assert!(l.contains("linky\tbare\t0.1.0\tenabled\tok"), "{l}");
    assert!(l.contains("exdup\tbare\t0.1.0\tdisabled\tok"), "{l}");
    // disable
    m.ok(&["plugin", "disable", "linky"]);
    assert!(!m.settings().contains("linky"));
    m.ok(&["plugin", "enable", "exdup"]);
    // remove: dir, lock, enabled
    m.ok(&["plugin", "remove", "exdup"]);
    assert!(!m.installed("bare", "exdup").exists());
    assert!(!m.lock().contains("exdup"));
    assert!(!m.settings().contains("exdup"));
    assert!(m.settings().contains("execy"));
    let o = m.run(&["plugin", "remove", "exdup"]);
    assert_eq!(code(&o), 1);
}

#[test]
fn tampered_install_is_exit_4() {
    let m = M::new();
    m.plugin("runner", &[("plugin.toml", RUNNER), ("main.sh", RUNNER_SH)]);
    m.publish();
    m.add_market();
    m.install("runner");
    m.ok(&["plugin", "enable", "runner"]);
    fs::write(m.installed("bare", "runner").join("main.sh"), "echo evil\n").unwrap();
    let l = out(&m.ok(&["plugin", "list"]));
    assert!(l.contains("runner\tbare\t0.1.0\tenabled\tchanged"), "{l}");
    let o = m.run(&["plugin", "run", "runner", "--", "hello"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(err(&o).contains("plugin update"), "{}", err(&o));
    m.ok(&["plugin", "disable", "runner"]);
    let o = m.run(&["plugin", "enable", "runner"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(!m.settings().contains("runner"), "{}", m.settings());
    // update repairs it
    m.ok(&["plugin", "update", "runner", "--yes"]);
    m.ok(&["plugin", "enable", "runner"]);
}

#[test]
fn lint_dir_and_index() {
    let m = M::new();
    let d = m.p("work/plugins/linky");
    let o = m.run(&["plugin", "lint", d.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    // broken manifest
    let bad = m.p("bad");
    fs::create_dir_all(&bad).unwrap();
    fs::write(
        bad.join("plugin.toml"),
        LINKY.replace("prefix = \"ex\"", "prefix = \"E\""),
    )
    .unwrap();
    let o = m.run(&["plugin", "lint", bad.to_str().unwrap()]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(
        err(&o).contains("plugin.toml: error: mode[0].prefix"),
        "{}",
        err(&o)
    );
    // empty dir
    let o = m.run(&["plugin", "lint", m.p("cwd").to_str().unwrap()]);
    assert_eq!(code(&o), 1);
    // index: ok, then stale sha = 4
    m.publish();
    let w = m.p("work");
    let o = m.run(&["plugin", "lint", w.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    m.write_file("plugins/linky/extra.txt", "x");
    let o = m.run(&["plugin", "lint", w.to_str().unwrap()]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(err(&o).contains("palette-index.toml: "), "{}", err(&o));
    // default dir is `.`
    let o = {
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.args(["palette", "plugin", "lint"]).current_dir(&d);
        c.output().unwrap()
    };
    assert_eq!(code(&o), 0, "{}", err(&o));
}

#[test]
fn plugin_run_relays_and_exits_with_done_code() {
    let m = M::new();
    m.plugin("runner", &[("plugin.toml", RUNNER), ("main.sh", RUNNER_SH)]);
    m.publish();
    m.add_market();
    m.install("runner");
    let outf = m.p("OUT");
    let env = [("OUT", outf.to_str().unwrap())];
    // not enabled
    let o = m.run_env(&["plugin", "run", "runner", "--", "hello"], &env);
    assert_eq!(code(&o), 1, "{}", err(&o));
    m.ok(&["plugin", "enable", "runner"]);
    // unknown command
    let o = m.run_env(&["plugin", "run", "runner", "--", "nope"], &env);
    assert_eq!(code(&o), 2, "{}", err(&o));
    let o = m.run_env(&["plugin", "run", "runner"], &env);
    assert_eq!(code(&o), 2, "{}", err(&o));
    // the real thing
    let o = m.run_env(
        &["plugin", "run", "runner", "--", "hello", "--flag", "x y"],
        &env,
    );
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert_eq!(out(&o), "hi out\n");
    assert!(err(&o).contains("hi err"), "{}", err(&o));
    let rec = fs::read_to_string(&outf).unwrap();
    let mut lines = rec.lines();
    let hello: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["v"], 1);
    assert!(
        hello["dirs"]["data"]
            .as_str()
            .unwrap()
            .ends_with("magic/palette/plugins/runner"),
        "{hello}"
    );
    assert_eq!(
        hello["caps"].as_array().unwrap().len(),
        0,
        "no tty in tests"
    );
    let cli: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(cli["type"], "cli");
    assert_eq!(cli["id"], 1);
    assert_eq!(cli["argv"], serde_json::json!(["hello", "--flag", "x y"]));
    assert_eq!(cli["tty"], false);
    assert!(cli["cwd"].as_str().unwrap().ends_with("cwd"), "{cli}");
    assert_eq!(
        lines.next().unwrap(),
        "{\"type\":\"shutdown\"}",
        "shutdown after done"
    );
}

/// The committed `palette-index.toml` must match the files under `plugins/`; on a mismatch the
/// message holds the right sha256 lines to paste.
#[test]
fn repo_index_is_current_and_lints() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = fs::read_to_string(root.join("palette-index.toml")).unwrap();
    let idx: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(idx["schema"].as_integer(), Some(1));
    let mut stale = Vec::new();
    let plugins = idx["plugin"].as_array().unwrap();
    assert!(plugins.len() >= 2);
    for p in plugins {
        let name = p["name"].as_str().unwrap();
        let path = p["path"].as_str().unwrap();
        let want = dir_sha256(&root.join(path)).unwrap();
        if p["sha256"].as_str() != Some(want.as_str()) {
            stale.push(format!("{name}: sha256 = \"{want}\""));
        }
    }
    assert!(
        stale.is_empty(),
        "palette-index.toml is stale, set:\n{}",
        stale.join("\n")
    );
    let o = Command::new(env!("CARGO_BIN_EXE_magic"))
        .args(["palette", "plugin", "lint"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
}

#[test]
fn market_add_name_ref_lock() {
    let m = M::new();
    m.publish();
    let url = m.url();
    // bad ref / bad name: usage-level refusal, nothing written
    let o = m.run(&["marketplace", "add", &url, "--ref", "--x", "--yes"]);
    assert_ne!(code(&o), 0);
    let o = m.run(&["marketplace", "add", &url, "--name", "Bad Name", "--yes"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(m.settings().is_empty());
    let o = m.run(&[
        "marketplace",
        "add",
        &url,
        "--name",
        "acme",
        "--ref",
        "nope",
        "--yes",
    ]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(m.settings().is_empty(), "{}", m.settings());
    m.ok(&[
        "marketplace",
        "add",
        &url,
        "--name",
        "acme",
        "--ref",
        "main",
        "--yes",
    ]);
    let s = m.settings();
    assert!(
        s.contains("name = \"acme\"") && s.contains("ref = \"main\""),
        "{s}"
    );
    // the daemon reads the same file: a key it rejects drops the whole palette.toml
    let parsed = palette_core::settings::Settings::parse(&s).expect("daemon parses palette.toml");
    assert_eq!(parsed.marketplaces[0].name, "acme");
    assert_eq!(parsed.marketplaces[0].git_ref.as_deref(), Some("main"));
    let l = m.lock();
    assert!(
        l.contains("[market.acme]") && l.contains("ref = \"main\""),
        "{l}"
    );
    let o = m.ok(&["marketplace", "list"]);
    assert!(out(&o).starts_with("acme\t"), "{}", out(&o));
    // the plugin installs from the named market; its lock entry survives
    m.ok(&["plugin", "install", "linky@acme", "--yes"]);
    assert!(m.lock().contains("[market.acme]"), "{}", m.lock());
}

// ---- plugin add: marketplace + install + enable in one step ----

impl M {
    fn only_linky(&self) {
        fs::remove_dir_all(self.p("work/plugins/execy")).unwrap();
    }

    fn enabled(&self) -> String {
        let s = self.settings();
        let t: toml::Table = toml::from_str(&s).unwrap_or_default();
        format!("{:?}", t.get("plugins"))
    }
}

#[test]
fn plugin_add_does_everything_in_one_command() {
    let m = M::new();
    m.only_linky();
    let sha = m.publish();
    let url = m.url();
    let o = m.ok(&["plugin", "add", &url, "--yes", "--no-restart"]);
    let e = err(&o);
    assert!(e.contains("linky") && e.contains(&sha), "{e}");
    assert!(e.contains("enabled linky@bare"), "{e}");
    let s = m.settings();
    assert!(s.contains("name = \"bare\""), "{s}");
    assert!(m.enabled().contains("linky"), "{s}");
    assert!(m.lock().contains("linky@bare"));
    assert!(m.lock().contains("[market.bare]"), "{}", m.lock());
    assert!(m.installed("bare", "linky").join("plugin.toml").exists());
    // again: marketplace reused, nothing changes
    let o = m.ok(&["plugin", "add", &url, "--yes", "--no-restart"]);
    assert!(err(&o).contains("already installed"), "{}", err(&o));
    assert_eq!(m.settings().matches("[[marketplace]]").count(), 1);
    assert_eq!(m.enabled().matches("linky").count(), 1, "{}", m.settings());
}

#[test]
fn plugin_add_names_the_plugin_after_a_colon() {
    let m = M::new();
    m.publish();
    let spec = format!("{}:linky", m.url());
    m.ok(&["plugin", "add", &spec, "--yes", "--no-restart"]);
    assert!(m.installed("bare", "linky").exists());
    assert!(!m.installed("bare", "execy").exists());
    // the exec plugin never runs at install
    let spec = format!("{}:execy", m.url());
    m.ok(&["plugin", "add", &spec, "--yes", "--no-restart"]);
    assert!(!m.marker().exists());
}

#[test]
fn plugin_add_errors_leave_nothing_behind() {
    let m = M::new();
    m.publish();
    let url = m.url();
    // two plugins, none named: exit 2, both names listed
    let o = m.run(&["plugin", "add", &url, "--yes"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(
        err(&o).contains("linky") && err(&o).contains("execy"),
        "{}",
        err(&o)
    );
    // unknown plugin: exit 3
    let spec = format!("{url}:nope");
    let o = m.run(&["plugin", "add", &spec, "--yes"]);
    assert_eq!(code(&o), 3, "{}", err(&o));
    // no consent: exit 1
    let spec = format!("{url}:linky");
    let o = m.run(&["plugin", "add", &spec]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("--yes"), "{}", err(&o));
    assert_eq!(m.settings(), "");
    assert_eq!(m.lock(), "");
    assert!(!m.p("cache/magic/palette/src/bare").exists());
    // a bad url is a usage error
    let o = m.run(&["plugin", "add", "ftp://x/y", "--yes"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
}

#[test]
fn plugin_add_disables_the_same_plugin_from_another_marketplace() {
    let m = M::new();
    m.only_linky();
    m.publish();
    let url = m.url();
    // linky@default (the default marketplace points at the same repo), enabled by name
    let env = [("MAGIC_PALETTE_DEFAULT_URL", url.as_str())];
    let o = m.run_env(&["plugin", "install", "linky@default", "--yes"], &env);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = m.run_env(&["plugin", "enable", "linky@default"], &env);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(m.settings().contains("linky"), "{}", m.settings());
    let o = m.run_env(&["plugin", "add", &url, "--yes", "--no-restart"], &env);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("disabled linky@default"), "{}", err(&o));
    let s = m.settings();
    assert!(
        s.contains("linky@bare") && !s.contains("linky@default"),
        "{s}"
    );
    assert!(!s.contains("\"linky\","), "{s}");
}

#[test]
fn plugin_add_disables_a_bundled_plugin_with_the_same_prefix() {
    let m = M::new();
    m.only_linky();
    // a bundled plugin `bund` that owns prefix `ex`, installed + enabled from the default market
    m.plugin(
        "bund",
        &[(
            "plugin.toml",
            &LINKY
                .replace("\"linky\"", "\"bund\"")
                .replace("declarative", "bundled")
                .replace("\n[permissions]", "\nbackground = true\n[permissions]")
                .replace("url = \"https://example.com/?q={query}\"\n", ""),
        )],
    );
    m.publish();
    let url = m.url();
    let env = [("MAGIC_PALETTE_DEFAULT_URL", url.as_str())];
    let o = m.run_env(&["plugin", "install", "bund@default", "--yes"], &env);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = m.run_env(&["plugin", "enable", "bund"], &env);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let spec = format!("{url}:linky");
    let o = m.run_env(&["plugin", "add", &spec, "--yes", "--no-restart"], &env);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("disabled bund@default"), "{}", err(&o));
    let s = m.settings();
    assert!(s.contains("linky") && !s.contains("bund"), "{s}");
}
