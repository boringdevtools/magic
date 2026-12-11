//! Raw args → [`Action`] (own parser, no clap) and the usage text. Pure.

pub const USAGE: &str = "usage: magic drive init <name> <local> <remote:path> [--mirror <remote:path>]... [--merge] [--no-encrypt] [--yes] [--host <h>]
       magic drive once [name...] [--dry-run] [--force]
       magic drive status [name] [--format jsonl|pretty]
       magic drive resync <name> --from local|remote|newer [--yes]
       magic drive key export <name> [--yes] | key import <name>
       magic drive run [name...] | install [name...] [--force] | uninstall [name...]
       magic drive trash <name> [--prune] | check <name> | config | -h|--help
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Jsonl,
    Pretty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    Local,
    Remote,
    Newer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Init {
        name: String,
        local: String,
        remote: String,
        mirrors: Vec<String>,
        merge: bool,
        no_encrypt: bool,
        yes: bool,
        host: Option<String>,
    },
    Once {
        names: Vec<String>,
        dry_run: bool,
        force: bool,
    },
    Status {
        name: Option<String>,
        format: Option<Format>,
    },
    Resync {
        name: String,
        from: From,
        yes: bool,
    },
    KeyExport {
        name: String,
        yes: bool,
    },
    KeyImport {
        name: String,
    },
    Run {
        names: Vec<String>,
    },
    Install {
        names: Vec<String>,
        force: bool,
    },
    Uninstall {
        names: Vec<String>,
    },
    Trash {
        name: String,
        prune: bool,
    },
    Check {
        name: String,
    },
    Config,
    Help,
}

/// `Err(msg)` = usage error (exit 2). Empty `args` = `Help`.
pub fn parse(args: &[String]) -> Result<Action, String> {
    let Some(first) = args.first() else {
        return Ok(Action::Help);
    };
    let rest = &args[1..];
    match first.as_str() {
        "-h" | "--help" => {
            let (pos, _) = scan(rest, &[])?;
            no_pos(&pos, "help")?;
            Ok(Action::Help)
        }
        "init" => {
            let (pos, fl) = scan(
                rest,
                &[
                    ("--mirror", true),
                    ("--merge", false),
                    ("--no-encrypt", false),
                    ("--yes", false),
                    ("--host", true),
                ],
            )?;
            let [name, local, remote] = pos.as_slice() else {
                return Err(if pos.len() > 3 {
                    "init: too many arguments".into()
                } else {
                    "init: need <name> <local> <remote:path>".into()
                });
            };
            Ok(Action::Init {
                name: name.clone(),
                local: local.clone(),
                remote: remote.clone(),
                mirrors: fl
                    .iter()
                    .filter(|(n, _)| n == "--mirror")
                    .filter_map(|(_, v)| v.clone())
                    .collect(),
                merge: has(&fl, "--merge"),
                no_encrypt: has(&fl, "--no-encrypt"),
                yes: has(&fl, "--yes"),
                host: val(&fl, "--host"),
            })
        }
        "once" => {
            let (pos, fl) = scan(rest, &[("--dry-run", false), ("--force", false)])?;
            Ok(Action::Once {
                names: pos,
                dry_run: has(&fl, "--dry-run"),
                force: has(&fl, "--force"),
            })
        }
        "status" => {
            let (pos, fl) = scan(rest, &[("--format", true)])?;
            if pos.len() > 1 {
                return Err("status: too many arguments".into());
            }
            let format = match val(&fl, "--format").as_deref() {
                None => None,
                Some("jsonl") => Some(Format::Jsonl),
                Some("pretty") => Some(Format::Pretty),
                Some(f) => {
                    return Err(format!("status: --format must be jsonl or pretty, got {f}"));
                }
            };
            Ok(Action::Status {
                name: pos.first().cloned(),
                format,
            })
        }
        "resync" => {
            let (pos, fl) = scan(rest, &[("--from", true), ("--yes", false)])?;
            let from = match val(&fl, "--from").as_deref() {
                Some("local") => From::Local,
                Some("remote") => From::Remote,
                Some("newer") => From::Newer,
                Some(f) => {
                    return Err(format!(
                        "resync: --from must be local|remote|newer, got {f}"
                    ));
                }
                None => return Err("resync: need --from local|remote|newer".into()),
            };
            Ok(Action::Resync {
                name: one(&pos, "resync", "<name>")?,
                from,
                yes: has(&fl, "--yes"),
            })
        }
        "key" => {
            let Some((sub, rest)) = rest.split_first() else {
                return Err("key: missing export|import".into());
            };
            match sub.as_str() {
                "export" => {
                    let (pos, fl) = scan(rest, &[("--yes", false)])?;
                    Ok(Action::KeyExport {
                        name: one(&pos, "key export", "<name>")?,
                        yes: has(&fl, "--yes"),
                    })
                }
                "import" => {
                    let (pos, _) = scan(rest, &[])?;
                    Ok(Action::KeyImport {
                        name: one(&pos, "key import", "<name>")?,
                    })
                }
                o => Err(format!("key: unknown subcommand {o}")),
            }
        }
        "run" => {
            let (pos, _) = scan(rest, &[])?;
            Ok(Action::Run { names: pos })
        }
        "install" => {
            let (pos, fl) = scan(rest, &[("--force", false)])?;
            Ok(Action::Install {
                names: pos,
                force: has(&fl, "--force"),
            })
        }
        "uninstall" => {
            let (pos, _) = scan(rest, &[])?;
            Ok(Action::Uninstall { names: pos })
        }
        "trash" => {
            let (pos, fl) = scan(rest, &[("--prune", false)])?;
            Ok(Action::Trash {
                name: one(&pos, "trash", "<name>")?,
                prune: has(&fl, "--prune"),
            })
        }
        "check" => {
            let (pos, _) = scan(rest, &[])?;
            Ok(Action::Check {
                name: one(&pos, "check", "<name>")?,
            })
        }
        "config" => {
            let (pos, _) = scan(rest, &[])?;
            no_pos(&pos, "config")?;
            Ok(Action::Config)
        }
        f if f.starts_with('-') => Err(format!("unknown flag {f}")),
        o => Err(format!("unknown command {o}")),
    }
}

type Flags = Vec<(String, Option<String>)>;

/// Splits `rest` into positionals and known flags (`--flag v` or `--flag=v`).
fn scan(rest: &[String], known: &[(&str, bool)]) -> Result<(Vec<String>, Flags), String> {
    let mut pos = Vec::new();
    let mut flags: Flags = Vec::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        if !a.starts_with('-') || a == "-" {
            pos.push(a.clone());
            continue;
        }
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (a.as_str(), None),
        };
        let Some((_, takes)) = known.iter().find(|(k, _)| *k == name) else {
            return Err(format!("unknown flag {name}"));
        };
        let v = if *takes {
            match inline {
                Some(v) => Some(v),
                None => Some(
                    it.next()
                        .ok_or_else(|| format!("{name}: missing value"))?
                        .clone(),
                ),
            }
        } else if inline.is_some() {
            return Err(format!("{name}: takes no value"));
        } else {
            None
        };
        flags.push((name.to_string(), v));
    }
    Ok((pos, flags))
}

fn has(fl: &Flags, name: &str) -> bool {
    fl.iter().any(|(n, _)| n == name)
}

fn val(fl: &Flags, name: &str) -> Option<String> {
    fl.iter()
        .rev()
        .find(|(n, _)| n == name)
        .and_then(|(_, v)| v.clone())
}

fn one(pos: &[String], cmd: &str, what: &str) -> Result<String, String> {
    match pos {
        [] => Err(format!("{cmd}: missing {what}")),
        [x] => Ok(x.clone()),
        _ => Err(format!("{cmd}: too many arguments")),
    }
}

fn no_pos(pos: &[String], cmd: &str) -> Result<(), String> {
    match pos.first() {
        None => Ok(()),
        Some(x) => Err(format!("{cmd}: unexpected argument {x}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Action, String> {
        let v: Vec<String> = s.split_whitespace().map(String::from).collect();
        parse(&v)
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn table() {
        assert_eq!(p(""), Ok(Action::Help));
        assert_eq!(p("-h"), Ok(Action::Help));
        assert_eq!(p("--help"), Ok(Action::Help));
        assert_eq!(p("config"), Ok(Action::Config));
        assert_eq!(
            p(
                "init docs ~/Drive box:d --mirror b2:x --mirror=s:y --merge --no-encrypt --yes --host h1"
            ),
            Ok(Action::Init {
                name: "docs".into(),
                local: "~/Drive".into(),
                remote: "box:d".into(),
                mirrors: names(&["b2:x", "s:y"]),
                merge: true,
                no_encrypt: true,
                yes: true,
                host: Some("h1".into()),
            })
        );
        assert_eq!(
            p("init a /x r:p"),
            Ok(Action::Init {
                name: "a".into(),
                local: "/x".into(),
                remote: "r:p".into(),
                mirrors: vec![],
                merge: false,
                no_encrypt: false,
                yes: false,
                host: None,
            })
        );
        assert_eq!(
            p("once"),
            Ok(Action::Once {
                names: vec![],
                dry_run: false,
                force: false
            })
        );
        assert_eq!(
            p("once a b --dry-run --force"),
            Ok(Action::Once {
                names: names(&["a", "b"]),
                dry_run: true,
                force: true
            })
        );
        assert_eq!(
            p("status"),
            Ok(Action::Status {
                name: None,
                format: None
            })
        );
        assert_eq!(
            p("status a --format pretty"),
            Ok(Action::Status {
                name: Some("a".into()),
                format: Some(Format::Pretty)
            })
        );
        assert_eq!(
            p("status --format=jsonl"),
            Ok(Action::Status {
                name: None,
                format: Some(Format::Jsonl)
            })
        );
        assert_eq!(
            p("resync a --from newer --yes"),
            Ok(Action::Resync {
                name: "a".into(),
                from: From::Newer,
                yes: true
            })
        );
        assert_eq!(
            p("resync a --from local"),
            Ok(Action::Resync {
                name: "a".into(),
                from: From::Local,
                yes: false
            })
        );
        assert_eq!(
            p("resync a --from=remote"),
            Ok(Action::Resync {
                name: "a".into(),
                from: From::Remote,
                yes: false
            })
        );
        assert_eq!(
            p("key export a --yes"),
            Ok(Action::KeyExport {
                name: "a".into(),
                yes: true
            })
        );
        assert_eq!(
            p("key import a"),
            Ok(Action::KeyImport { name: "a".into() })
        );
        assert_eq!(
            p("run a b"),
            Ok(Action::Run {
                names: names(&["a", "b"])
            })
        );
        assert_eq!(p("run"), Ok(Action::Run { names: vec![] }));
        assert_eq!(
            p("install a --force"),
            Ok(Action::Install {
                names: names(&["a"]),
                force: true
            })
        );
        assert_eq!(
            p("uninstall a"),
            Ok(Action::Uninstall {
                names: names(&["a"])
            })
        );
        assert_eq!(
            p("trash a --prune"),
            Ok(Action::Trash {
                name: "a".into(),
                prune: true
            })
        );
        assert_eq!(
            p("trash a"),
            Ok(Action::Trash {
                name: "a".into(),
                prune: false
            })
        );
        assert_eq!(p("check a"), Ok(Action::Check { name: "a".into() }));
    }

    #[test]
    fn usage_errors() {
        for bad in [
            "bogus",
            "--bogus",
            "init a b",
            "init a b c d",
            "init a b c --bogus",
            "init a b c --mirror",
            "init a b c --yes=1",
            "once --nope",
            "status a b",
            "status --format xml",
            "resync a",
            "resync --from local",
            "resync a --from sideways",
            "key",
            "key frob a",
            "key export",
            "key import a b",
            "trash",
            "trash a b",
            "check",
            "config x",
            "-h x",
            "install --x",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }
}
