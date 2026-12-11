//! `teach new`: a skeleton doc from `--help` text (or from another source via [`write_skeleton`]).
//! Hazard rules (teach-2-eval.md 2.8, C13): `--help` is always the last argument, at most 40
//! runs, 5 s and 64 KiB per run, every argv echoed on stderr, stdin null. A skeleton holds
//! `TODO` strings, so `teach lint` and `teach <tool>` refuse it until a human fills them in.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::Result;

use super::helpparse::{self, Sub};
use super::paths::Paths;
use super::types::{Auth, Command as DocCommand, Doc, Gotcha, Kind, Task};
use super::{coded, doc, store};

pub const MAX_RUNS: usize = 40;
const MAX_COMMANDS: usize = 40;
const TIMEOUT: Duration = Duration::from_secs(5);
const READ_CAP: u64 = 64 * 1024;

/// argv (without the program) for each name below `prefix`; every one ends in `--help`.
/// At most `budget` entries.
pub fn plan_argv(prefix: &[String], names: &[String], budget: usize) -> Vec<Vec<String>> {
    names
        .iter()
        .take(budget)
        .map(|n| {
            let mut a = prefix.to_vec();
            a.push(n.clone());
            a.push("--help".into());
            a
        })
        .collect()
}

/// Walks the help texts. `run` gets an argv and returns the help text (`None` = failed or
/// timed out; the crawl goes on). Depth 1: commands of `--help`; depth 2 adds `<sub> <child>`
/// names read from `<sub> --help`. Runs: `--help`, then one per top-level command, ≤ 40.
pub fn crawl(depth: u8, run: &mut dyn FnMut(&[String]) -> Option<String>) -> Vec<Sub> {
    let root = run(&["--help".to_string()]).unwrap_or_default();
    let top = helpparse::parse_commands(&root);
    let names: Vec<String> = top.iter().map(|s| s.name.clone()).collect();
    let mut out = Vec::new();
    let plan = plan_argv(&[], &names, MAX_RUNS - 1);
    for (sub, argv) in top
        .iter()
        .zip(plan.iter().map(Some).chain(std::iter::repeat(None)))
    {
        out.push(sub.clone());
        let Some(argv) = argv else { continue };
        let text = run(argv).unwrap_or_default();
        if depth >= 2 {
            for c in helpparse::parse_commands(&text) {
                out.push(Sub {
                    name: format!("{} {}", sub.name, c.name),
                    summary: c.summary,
                });
            }
        }
    }
    out
}

fn clean(s: &str) -> String {
    let mut t: String = s.chars().filter(|c| !c.is_control()).collect();
    while t.contains("{{") {
        t = t.replace("{{", "{ {");
    }
    while doc::string_problem(&t).is_some() && !t.is_empty() {
        if t.len() > 300 {
            let mut n = 300;
            while !t.is_char_boundary(n) {
                n -= 1;
            }
            t.truncate(n);
        } else {
            t.clear();
        }
    }
    let t = t.trim().to_string();
    if t.is_empty() { "TODO".into() } else { t }
}

/// The skeleton of a CLI doc: the commands plus `TODO` placeholders.
pub fn help_doc(tool: &str, subs: &[Sub]) -> Doc {
    Doc {
        schema: 1,
        name: tool.into(),
        kind: Kind::Cli,
        summary: "TODO".into(),
        doc_version: 1,
        tool_version: None,
        vars: vec![],
        auth: Some(Auth {
            steps: vec!["TODO".into()],
            check: None,
        }),
        tasks: vec![Task {
            title: "TODO".into(),
            run: "TODO".into(),
            parse: None,
        }],
        gotchas: vec![Gotcha {
            text: "TODO".into(),
        }],
        output: None,
        commands: subs
            .iter()
            .take(MAX_COMMANDS)
            .map(|s| DocCommand {
                name: s.name.clone(),
                summary: clean(&s.summary),
            })
            .collect(),
        api: None,
        endpoints: vec![],
    }
}

fn q(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

fn opt(out: &mut String, key: &str, v: &Option<String>) {
    if let Some(v) = v {
        out.push_str(&format!("{key} = {}\n", q(v)));
    }
}

/// TOML text of a doc (all schema-1 sections).
pub fn skeleton(d: &Doc) -> String {
    let mut o = String::from(
        "# Skeleton from `magic teach new`: fill every TODO, then run `magic teach lint`.\n",
    );
    o.push_str(&format!(
        "schema = {}\nname = {}\nkind = {}\nsummary = {}\ndoc_version = {}\n",
        d.schema,
        q(&d.name),
        q(d.kind.as_str()),
        q(&d.summary),
        d.doc_version
    ));
    opt(&mut o, "tool_version", &d.tool_version);
    for v in &d.vars {
        o.push_str(&format!(
            "\n[[var]]\nname = {}\ndescription = {}\n",
            q(&v.name),
            q(&v.description)
        ));
        opt(&mut o, "example", &v.example);
        opt(&mut o, "default", &v.default);
        if v.secret {
            o.push_str("secret = true\n");
        }
    }
    if let Some(a) = &d.api {
        o.push_str(&format!(
            "\n[api]\nbase_url = {}\nauth = {}\ntoken_var = {}\n",
            q(&a.base_url),
            q(&a.auth),
            q(&a.token_var)
        ));
    }
    if let Some(a) = &d.auth {
        let steps: Vec<String> = a.steps.iter().map(|s| q(s)).collect();
        o.push_str(&format!("\n[auth]\nsteps = [{}]\n", steps.join(", ")));
        opt(&mut o, "check", &a.check);
    }
    if let Some(p) = &d.output {
        o.push_str("\n[output]\n");
        opt(&mut o, "json_flag", &p.json_flag);
        opt(&mut o, "errors", &p.errors);
        opt(&mut o, "paging", &p.paging);
    }
    for t in &d.tasks {
        o.push_str(&format!(
            "\n[[task]]\ntitle = {}\nrun = {}\n",
            q(&t.title),
            q(&t.run)
        ));
        opt(&mut o, "parse", &t.parse);
    }
    for g in &d.gotchas {
        o.push_str(&format!("\n[[gotcha]]\ntext = {}\n", q(&g.text)));
    }
    for c in &d.commands {
        o.push_str(&format!(
            "\n[[command]]\nname = {}\nsummary = {}\n",
            q(&c.name),
            q(&c.summary)
        ));
    }
    for e in &d.endpoints {
        o.push_str(&format!(
            "\n[[endpoint]]\nmethod = {}\npath = {}\nsummary = {}\n",
            q(&e.method),
            q(&e.path),
            q(&e.summary)
        ));
    }
    o
}

/// Fails (exit 1) when the doc for `tool` exists; also checks the name.
pub fn check_target(tool: &str, paths: &Paths) -> Result<PathBuf> {
    if !doc::valid_doc_name(tool) {
        return Err(coded(2, "new: <tool> must match [a-z0-9][a-z0-9-]{0,39}"));
    }
    let path = paths.local_doc(tool);
    if path.exists() {
        return Err(coded(
            1,
            format!("{} exists; not overwriting", path.display()),
        ));
    }
    Ok(path)
}

/// Creates `path` (mode 0644) with `bytes`, never replacing an existing file (exit 1).
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(coded(
                1,
                format!("{} exists; not overwriting", path.display()),
            ));
        }
        Err(e) => return Err(e.into()),
    };
    if let Err(e) = f.write_all(bytes).and_then(|()| f.sync_all()) {
        let _ = std::fs::remove_file(path);
        return Err(e.into());
    }
    Ok(())
}

/// `new <tool> --from-openapi <file|->`: OpenAPI 3 JSON (≤ 8 MiB) → api skeleton.
/// YAML input = exit 2 with the `yq -o json` hint; other conversion errors exit 1.
pub fn from_openapi(tool: &str, file: &str, tag: Option<&str>, paths: &Paths) -> Result<PathBuf> {
    check_target(tool, paths)?;
    let cap = super::openapi::MAX_BYTES as u64 + 1;
    let mut buf = Vec::new();
    if file == "-" {
        std::io::stdin().take(cap).read_to_end(&mut buf)?;
    } else {
        std::fs::File::open(file)
            .map_err(|e| coded(1, format!("{file}: {e}")))?
            .take(cap)
            .read_to_end(&mut buf)?;
    }
    let text = String::from_utf8(buf).map_err(|_| coded(1, "openapi: input is not UTF-8"))?;
    let (d, warnings) = super::openapi::convert(&text, tool, tag).map_err(|e| {
        let code = if matches!(e, super::openapi::OpenapiError::Yaml) {
            2
        } else {
            1
        };
        coded(code, format!("openapi: {e}"))
    })?;
    for w in warnings {
        eprintln!("teach: warning: {}", store::escape_controls(&w));
    }
    write_skeleton(&d, paths)
}

/// Writes the skeleton of `d` to the local docs dir, never over an existing file.
/// Prints the hint on stderr; the caller prints the returned path on stdout.
pub fn write_skeleton(d: &Doc, paths: &Paths) -> Result<PathBuf> {
    let path = check_target(&d.name, paths)?;
    write_new(&path, skeleton(d).as_bytes())?;
    eprintln!(
        "fill the TODOs, then run `magic teach lint {}`",
        path.display()
    );
    Ok(path)
}

/// First executable `name` on `path_var` (an absolute path).
pub fn which(name: &str, path_var: &std::ffi::OsStr) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    if name.is_empty() || name.contains('/') {
        return None;
    }
    std::env::split_paths(path_var)
        .map(|d| d.join(name))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
        .and_then(|p| std::path::absolute(p).ok())
}

fn read_capped(mut r: impl Read) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = r.by_ref().take(READ_CAP).read_to_end(&mut buf);
    buf
}

/// One run of `<exe> <argv>`: stdin null, 5 s, 64 KiB per stream. `None` on spawn failure or
/// timeout (the child is killed). Help on stderr counts when stdout is empty.
fn run_help(exe: &Path, argv: &[String], timeout: Duration) -> Option<String> {
    eprintln!("run: {} {}", exe.display(), argv.join(" "));
    let mut child = Command::new(exe)
        .args(argv)
        .env("NO_COLOR", "1")
        .env("PAGER", "cat")
        .env("TERM", "dumb")
        .env("CI", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| eprintln!("  failed to start: {e}"))
        .ok()?;
    let (tx, rx) = mpsc::channel();
    for (i, s) in [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .enumerate()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send((i, s.map(read_capped).unwrap_or_default()));
        });
    }
    let start = Instant::now();
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                timed_out = true;
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break,
        }
    }
    // Readers may be held open by grandchildren: wait briefly, never join.
    let mut bufs = [Vec::new(), Vec::new()];
    for _ in 0..2 {
        if let Ok((i, b)) = rx.recv_timeout(Duration::from_millis(300)) {
            bufs[i] = b;
        }
    }
    if timed_out {
        eprintln!("  timed out after {}s, killed", timeout.as_secs());
        return None;
    }
    let [out, errb] = bufs;
    let pick = if out.is_empty() { errb } else { out };
    Some(String::from_utf8_lossy(&pick).into_owned())
}

/// `teach new <tool> --from-help`: returns the written skeleton path.
pub fn from_help(tool: &str, depth: u8, paths: &Paths) -> Result<PathBuf> {
    check_target(tool, paths)?;
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let Some(exe) = which(tool, &path_var) else {
        return Err(coded(1, format!("{tool}: not found on PATH")));
    };
    eprintln!("tool: {}", exe.display());
    let mut runs = 0usize;
    let subs = crawl(depth, &mut |argv| {
        runs += 1;
        run_help(&exe, argv, TIMEOUT)
    });
    if subs.is_empty() {
        eprintln!("hint: no \"Commands:\" block found; the skeleton has no [[command]]");
    }
    if subs.len() > MAX_COMMANDS {
        eprintln!(
            "hint: {} commands found, kept the first {MAX_COMMANDS}",
            subs.len()
        );
    }
    write_skeleton(&help_doc(tool, &subs), paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn argv_ends_in_help_and_is_capped() {
        let names: Vec<String> = (0..60).map(|i| format!("c{i}")).collect();
        let v = plan_argv(&[], &names, 39);
        assert_eq!(v.len(), 39);
        assert!(v.iter().all(|a| a.last().unwrap() == "--help"));
        assert_eq!(v[0], s(&["c0", "--help"]));
        assert_eq!(
            plan_argv(&s(&["apps"]), &s(&["create"]), 5),
            vec![s(&["apps", "create", "--help"])]
        );
    }

    fn fake(argv: &[String]) -> Option<String> {
        let a: Vec<&str> = argv.iter().map(String::as_str).collect();
        Some(match a.as_slice() {
            ["--help"] => {
                "Commands:\n  apps  Manage apps\n  slow  Sleeps\n  login  Log in\n".into()
            }
            ["apps", "--help"] => "Commands:\n  create  Make one\n  list, ls  List\n".into(),
            _ => "nothing".into(),
        })
    }

    #[test]
    fn crawl_depths_and_skips_failures() {
        let mut log = Vec::new();
        let d1 = crawl(1, &mut |a| {
            log.push(a.join(" "));
            if a[0] == "slow" { None } else { fake(a) }
        });
        assert_eq!(
            log,
            ["--help", "apps --help", "slow --help", "login --help"]
        );
        assert_eq!(
            d1.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["apps", "slow", "login"]
        );
        let d2 = crawl(2, &mut fake);
        assert_eq!(
            d2.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["apps", "apps create", "apps list", "slow", "login"]
        );
    }

    #[test]
    fn crawl_run_cap() {
        let mut n = 0;
        let out = crawl(1, &mut |a| {
            n += 1;
            if a[0] == "--help" {
                let mut t = String::from("Commands:\n");
                for i in 0..60 {
                    t.push_str(&format!(
                        "  c{}  x\n",
                        ["a", "b", "c"][i % 3].repeat(i / 3 + 1)
                    ));
                }
                Some(t)
            } else {
                None
            }
        });
        assert_eq!(n, MAX_RUNS);
        assert_eq!(out.len(), 60);
    }

    #[test]
    fn skeleton_is_toml_and_lints_only_on_todo() {
        let subs = vec![
            Sub {
                name: "apps".into(),
                summary: "Manage \"apps\"\u{7}".into(),
            },
            Sub {
                name: "apps create".into(),
                summary: String::new(),
            },
        ];
        let d = help_doc("mytool", &subs);
        let text = skeleton(&d);
        let back = doc::parse(&text).unwrap();
        assert_eq!(back.commands.len(), 2);
        assert_eq!(back.commands[0].summary, "Manage \"apps\"");
        let issues = doc::lint(&text, "mytool");
        assert!(!issues.is_empty());
        for i in issues {
            assert!(i.msg.contains("TODO"), "{}", i.msg);
        }
    }

    #[test]
    fn write_skeleton_never_overwrites() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::from(
            Some(tmp.path().to_str().unwrap()),
            None,
            None,
            None,
            tmp.path(),
        );
        let d = help_doc("mytool", &[]);
        let path = write_skeleton(&d, &p).unwrap();
        assert_eq!(path, p.local_doc("mytool"));
        let before = std::fs::read(&path).unwrap();
        let e = write_skeleton(&d, &p).unwrap_err();
        assert_eq!(e.downcast_ref::<super::super::Coded>().unwrap().code, 1);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(write_skeleton(&help_doc("Bad Name", &[]), &p).is_err());
    }

    #[test]
    fn write_new_does_not_clobber_late_file() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("d.toml");
        write_new(&f, b"one").unwrap();
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o644
        );
        let e = write_new(&f, b"two").unwrap_err();
        assert_eq!(e.downcast_ref::<super::super::Coded>().unwrap().code, 1);
        assert_eq!(std::fs::read(&f).unwrap(), b"one");
    }

    #[test]
    fn clean_rewrites_template_braces() {
        assert_eq!(clean("a {{x}} b"), "a { {x}} b");
        assert!(!clean("{{{{y}}}}").contains("{{"));
    }

    #[test]
    fn which_finds_executables_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("x1");
        std::fs::write(&f, "").unwrap();
        assert!(which("x1", tmp.path().as_os_str()).is_none());
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(which("x1", tmp.path().as_os_str()), Some(f));
        assert!(which("../x1", tmp.path().as_os_str()).is_none());
    }
}
