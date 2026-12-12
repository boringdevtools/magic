//! cd exit export unset alias source jobs fg bg ee eee (T5).
use crate::envsrc::EnvOp;
use crate::exec::{Shell, err};
use std::io::Write;

/// Run builtin `argv[0]`; `out` is its stdout (redirect or `$(…)` capture).
pub fn run(sh: &mut Shell, argv: &[String], out: &mut dyn Write) -> i32 {
    let args = &argv[1..];
    let a1 = args.first().map(String::as_str);
    match argv[0].as_str() {
        "cd" => cd(sh, a1, out),
        "exit" => {
            let st = match a1.map(str::parse::<i32>) {
                None => sh.status,
                Some(Ok(n)) => n & 0xff,
                Some(Err(_)) => {
                    err("exit: numeric argument required");
                    2
                }
            };
            if sh.jobs.may_exit() {
                sh.exit = Some(st);
                st
            } else {
                1
            }
        }
        "export" if args.is_empty() => {
            for (k, v) in &sh.vars {
                let _ = writeln!(out, "export {k}={}", quote(v));
            }
            0
        }
        "export" => {
            for a in args {
                match a.split_once('=') {
                    Some((k, v)) if valid_name(k) => {
                        sh.vars.insert(k.into(), v.into());
                    }
                    None if valid_name(a) => {} // D1: every variable is exported already
                    _ => {
                        err(format_args!("export: not a valid name: {a}"));
                        return 1;
                    }
                }
            }
            0
        }
        "unset" => {
            for a in args {
                sh.vars.remove(a);
            }
            0
        }
        "alias" => alias(sh, args, out),
        "source" | "." => match a1 {
            Some(f) => source(sh, f),
            None => {
                err(format_args!("{}: filename argument required", argv[0]));
                2
            }
        },
        "jobs" => {
            sh.jobs.print(out);
            0
        }
        "fg" | "bg" => {
            let r = if argv[0] == "fg" {
                sh.jobs.fg(a1)
            } else {
                sh.jobs.bg(a1)
            };
            r.unwrap_or_else(|e| {
                err(format_args!("{}: {e}", argv[0]));
                1
            })
        }
        "ee" => {
            if matches!(a1, Some("exec" | "decrypt")) {
                let inp = match sh.pending_in.take() {
                    Some(p) => format!(" < {}", quote(&p)),
                    None => String::new(),
                };
                let shell = sh.vars.remove("MAGIC_SHELL");
                let st = sh.run_text(&format!("magic env {}{inp}", join_quoted(args)));
                if let Some(v) = shell {
                    sh.vars.insert("MAGIC_SHELL".into(), v);
                }
                return st;
            }
            let env = vec![("MAGIC_EE_WRAP".into(), "2".into())];
            wrapped(sh, "ee", &["magic", "env"], args, env)
        }
        "eee" => wrapped(sh, "eee", &["magic", "repo"], args, vec![]),
        other => {
            err(format_args!("{other}: not a builtin"));
            2
        }
    }
}

fn valid_name(k: &str) -> bool {
    let mut c = k.chars();
    c.next()
        .is_some_and(|f| f == '_' || f.is_ascii_alphabetic())
        && c.all(|x| x == '_' || x.is_ascii_alphanumeric())
}

/// POSIX single quoting.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn join_quoted(args: &[String]) -> String {
    args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ")
}

fn cd(sh: &mut Shell, a1: Option<&str>, out: &mut dyn Write) -> i32 {
    let target = match a1 {
        None => sh.vars.get("HOME").cloned().unwrap_or_else(|| "/".into()),
        Some("-") => match sh.vars.get("OLDPWD") {
            Some(d) => d.clone(),
            None => {
                err("cd: OLDPWD not set");
                return 1;
            }
        },
        Some(d) => d.to_string(),
    };
    let old = std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Err(e) = std::env::set_current_dir(&target) {
        let msg = match e.kind() {
            std::io::ErrorKind::NotFound => "no such file or directory".to_string(),
            std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
            _ => e.to_string(),
        };
        err(format_args!("cd: {target}: {msg}"));
        return 1;
    }
    let new = std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or(target);
    if a1 == Some("-") {
        let _ = writeln!(out, "{new}");
    }
    sh.vars.insert("OLDPWD".into(), old);
    sh.vars.insert("PWD".into(), new);
    0
}

fn alias(sh: &mut Shell, args: &[String], out: &mut dyn Write) -> i32 {
    if args.is_empty() {
        for (k, v) in &sh.aliases {
            let _ = writeln!(out, "alias {k}={}", quote(v));
        }
        return 0;
    }
    let mut st = 0;
    for a in args {
        match a.split_once('=') {
            Some((k, v)) if !k.is_empty() => {
                sh.aliases.insert(k.into(), v.into());
            }
            _ => match sh.aliases.get(a.as_str()) {
                Some(v) => {
                    let _ = writeln!(out, "alias {a}={}", quote(v));
                }
                None => {
                    err(format_args!("alias: {a}: not found"));
                    st = 1;
                }
            },
        }
    }
    st
}

/// Apply env-subset text (`source`, ee/eee stdout): parsed whole first (`envsrc`), then applied.
pub fn apply_env_text(sh: &mut Shell, text: &str, name: &str) -> i32 {
    let ops = match crate::envsrc::parse(text) {
        Ok(ops) => ops,
        Err((line, msg)) => {
            err(format_args!("source: {name}:{line}: {msg}"));
            return 1;
        }
    };
    let mut sink = std::io::sink();
    for op in ops {
        let v = sh.expand_vars();
        let w = |w: &crate::ast::Word| crate::expand::word_str(w, &v).map_err(|e| e.0);
        let r = match op {
            EnvOp::Set(k, x) => w(&x).map(|x| {
                sh.vars.insert(k, x);
                0
            }),
            EnvOp::Export(_) => Ok(0),
            EnvOp::Unset(ks) => Ok(ks.iter().fold(0, |_, k| {
                sh.vars.remove(k);
                0
            })),
            EnvOp::Cd(d) => w(&d).map(|d| cd(sh, Some(&d), &mut sink)),
            EnvOp::Alias(k, x) => w(&x).map(|x| {
                sh.aliases.insert(k, x);
                0
            }),
            EnvOp::Source(f) => w(&f).map(|f| source(sh, &f)),
        };
        match r {
            Ok(0) => {}
            Ok(st) => return st,
            Err(e) => {
                err(format_args!("source: {name}: {e}"));
                return 1;
            }
        }
    }
    0
}

fn source(sh: &mut Shell, path: &str) -> i32 {
    if sh.source_depth >= 4 {
        err(format_args!("source: {path}: nested too deep"));
        return 1;
    }
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            err(format_args!("source: {path}: {e}"));
            return 1;
        }
    };
    sh.source_depth += 1;
    let st = apply_env_text(sh, &text, path);
    sh.source_depth -= 1;
    st
}

/// ee/eee: run `magic …` as a foreground job with stdout piped; exit 0 → apply stdout as env text.
fn wrapped(
    sh: &mut Shell,
    name: &str,
    base: &[&str],
    args: &[String],
    env: Vec<(String, String)>,
) -> i32 {
    let mut argv: Vec<String> = base.iter().map(|s| s.to_string()).collect();
    argv.extend(args.iter().cloned());
    // the child must not see msh's own MAGIC_SHELL (it would pick the wrong glue)
    let shell = sh.vars.remove("MAGIC_SHELL");
    let (st, out) = sh.run_captured(argv, env);
    if let Some(v) = shell {
        sh.vars.insert("MAGIC_SHELL".into(), v);
    }
    if st != 0 {
        return st;
    }
    apply_env_text(sh, &out, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_quotes() {
        assert!(
            valid_name("A_1")
                && valid_name("_x")
                && !valid_name("1a")
                && !valid_name("a-b")
                && !valid_name("")
        );
        assert_eq!(quote("a'b"), r"'a'\''b'");
    }
}
