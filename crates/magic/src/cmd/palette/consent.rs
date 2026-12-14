//! Consent for plugin install/update and marketplace add: pure text plus the tty `y/N` prompt.
//! Everything that comes from a plugin or marketplace goes through `escape_controls`.

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, IsTerminal, Write};

use anyhow::Result;
use palette_core::manifest::{Manifest, Runtime};

use super::market::coded;
use crate::cmd::teach::store::escape_controls;

/// What the user is asked to accept.
pub struct Consent<'a> {
    pub key: &'a str,
    pub manifest: &'a Manifest,
    pub url: &'a str,
    pub commit: &'a str,
    pub sha256: &'a str,
    /// `git diff --no-index` of installed vs new; empty for a new install.
    pub diff: &'a str,
}

/// The consent text (stderr): identity, runtime, argv, every permission, modes, provenance, diff.
pub fn text(c: &Consent) -> String {
    let m = c.manifest;
    let e = escape_controls;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "{} ({}) version {}: {}",
        e(c.key),
        runtime_name(m.runtime),
        e(&m.version),
        e(&m.summary)
    );
    match m.runtime {
        Runtime::Exec => {
            let argv: Vec<String> = m.exec.iter().map(|a| e(a)).collect();
            let _ = writeln!(s, "  runs     {} (in the plugin dir)", argv.join(" "));
        }
        Runtime::Bundled => {
            let _ = writeln!(s, "  runs     magic-palette --plugin {}", e(&m.name));
        }
        Runtime::Declarative => {
            let _ = writeln!(
                s,
                "  runs     nothing (declarative: links and static items)"
            );
        }
    }
    let p = &m.permissions;
    let list = |v: &[String]| {
        if v.is_empty() {
            "none".to_string()
        } else {
            v.iter().map(|x| e(x)).collect::<Vec<_>>().join(", ")
        }
    };
    let _ = writeln!(s, "  net      {}", list(&p.net));
    let _ = writeln!(s, "  run      {}", list(&p.run));
    let _ = writeln!(s, "  secrets  {}", list(&p.secrets));
    let _ = writeln!(
        s,
        "  listen   {}",
        p.listen.as_deref().map_or("none".into(), e)
    );
    let _ = writeln!(s, "  fs       {}", list(&p.fs));
    if runtime_unenforced(m.runtime) {
        let _ = writeln!(
            s,
            "  note     permissions are not enforced for this runtime: the plugin runs with your rights"
        );
    }
    for md in &m.modes {
        let _ = write!(s, "  mode     {} (prefix {})", e(&md.id), e(&md.prefix));
        if let Some(u) = &md.url {
            let _ = write!(s, " opens {}", e(u));
        }
        s.push('\n');
    }
    for v in &m.views {
        let _ = writeln!(s, "  view     {}", e(&v.id));
    }
    if let Some(cli) = &m.cli
        && !cli.commands.is_empty()
    {
        let _ = writeln!(s, "  cli      {}", list(&cli.commands));
    }
    let _ = writeln!(
        s,
        "  url      {}\n  commit   {}\n  sha256   {}",
        e(c.url),
        e(c.commit),
        e(c.sha256)
    );
    if !c.diff.is_empty() {
        s.push_str(&e(c.diff));
        if !c.diff.ends_with('\n') {
            s.push('\n');
        }
    }
    s
}

fn runtime_name(r: Runtime) -> &'static str {
    match r {
        Runtime::Declarative => "declarative",
        Runtime::Exec => "exec",
        Runtime::Bundled => "bundled",
    }
}

fn runtime_unenforced(r: Runtime) -> bool {
    r != Runtime::Declarative
}

/// `--yes`, else tty `y/N` on /dev/tty; no tty and no `--yes` = exit 1, nothing written.
pub fn confirm(yes: bool, question: &str) -> Result<()> {
    if yes {
        return Ok(());
    }
    if std::io::stdin().is_terminal()
        && let Ok(tty) = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
    {
        let mut out = tty.try_clone()?;
        write!(out, "{question} [y/N] ")?;
        out.flush()?;
        let mut ans = String::new();
        BufReader::new(tty).read_line(&mut ans)?;
        if matches!(ans.trim(), "y" | "Y" | "yes") {
            return Ok(());
        }
        return Err(coded(1, "cancelled; nothing written"));
    }
    Err(coded(
        1,
        "needs a terminal or --yes to confirm; nothing written",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: &str, runtime: &str) -> Manifest {
        let t = format!(
            "schema = 1\nprotocol = 1\nname = \"x\"\nversion = \"1.2.3\"\nsummary = \"sum\"\nruntime = \"{runtime}\"\n{extra}"
        );
        palette_core::manifest::parse(&t).unwrap()
    }

    #[test]
    fn exec_text_has_everything_and_escapes() {
        let m = manifest(
            "exec = [\"./a\"]\n[permissions]\nnet = [\"h.example\"]\nrun = [\"p\"]\nsecrets = [\"s\"]\nlisten = \"127.0.0.1\"\nfs = [\"$HOME/x\"]\n[[mode]]\nid = \"a\"\nprefix = \"zz\"\ntitle = \"T\"\n",
            "exec",
        );
        let t = text(&Consent {
            key: "x@m\u{1b}[31m",
            manifest: &m,
            url: "https://u",
            commit: &"a".repeat(40),
            sha256: &"b".repeat(64),
            diff: "+new\n",
        });
        for w in [
            "1.2.3",
            "sum",
            "./a",
            "h.example",
            "127.0.0.1",
            "$HOME/x",
            "zz",
            "https://u",
            "+new",
        ] {
            assert!(t.contains(w), "{w} in {t}");
        }
        assert!(t.contains("\\u{1b}") && !t.contains('\u{1b}'));
        assert!(t.contains("not enforced"));
    }

    #[test]
    fn declarative_and_bundled_text() {
        let d = manifest("", "declarative");
        let t = text(&Consent {
            key: "x@m",
            manifest: &d,
            url: "u",
            commit: "c",
            sha256: "s",
            diff: "",
        });
        assert!(t.contains("runs     nothing") && !t.contains("not enforced"));
        let b = manifest("", "bundled");
        let t = text(&Consent {
            key: "x@m",
            manifest: &b,
            url: "u",
            commit: "c",
            sha256: "s",
            diff: "",
        });
        assert!(t.contains("magic-palette --plugin x"));
    }
}
