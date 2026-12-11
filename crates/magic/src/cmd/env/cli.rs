//! CLI parser (ee subcommands).
#![allow(dead_code)]

/// Every subcommand word (`ee <word>`); none may be a new/mv target name.
pub const WORDS: &[&str] = &[
    "use", "new", "edit", "rm", "mv", "ls", "show", "decrypt", "exec", "key", "lock", "migrate",
    "help", "sync", "restore", "op",
];

pub const USAGE: &str = "usage: ee [<name>]\n\
       ee use <name>\n\
       ee new <name> [--from <file|->]\n\
       ee edit [<name>]\n\
       ee rm <name>\n\
       ee mv <old> <new>\n\
       ee ls\n\
       ee show <name> [--reveal]\n\
       ee decrypt <name>\n\
       ee exec <name>... -- <cmd>...\n\
       ee key init [--no-keyring] [--passphrase-stdin]\n\
       ee key keyring on|off\n\
       ee key export [--out <file>] [--passphrase-stdin]\n\
       ee key import --from <file> [--passphrase-stdin]\n\
       ee key passwd [--passphrase-stdin]\n\
       ee key status\n\
       ee key rotate [--passphrase-stdin]\n\
       ee key store [--op]\n\
       ee lock\n\
       ee migrate [--dry-run] [--keep-plain]\n\
       ee sync [--dry-run] [--yes]\n\
       ee restore <name>|--all   (1Password copy replaces the local file)\n\
       ee help";

#[derive(Debug, PartialEq, Eq)]
pub struct Usage(pub String);

#[derive(Debug, PartialEq, Eq)]
pub enum FromSrc {
    Stdin,
    File(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum KeyCmd {
    Init {
        no_keyring: bool,
        passphrase_stdin: bool,
    },
    Keyring(bool),
    Export {
        out: Option<String>,
        passphrase_stdin: bool,
    },
    Import {
        from: String,
        passphrase_stdin: bool,
    },
    Passwd {
        passphrase_stdin: bool,
    },
    Status,
    Rotate {
        passphrase_stdin: bool,
    },
    Store {
        op: bool,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum OpCmd {
    Setup {
        vault: Option<String>,
        account: Option<String>,
        no_key: bool,
    },
    Status {
        remote: bool,
    },
    Off,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Pick,
    Use(String),
    New {
        name: String,
        from: Option<FromSrc>,
    },
    Edit(Option<String>),
    Rm(String),
    Mv(String, String),
    Ls,
    Show {
        name: String,
        reveal: bool,
    },
    Decrypt(String),
    Exec {
        names: Vec<String>,
        cmd: Vec<String>,
    },
    Key(KeyCmd),
    Lock,
    Migrate {
        dry_run: bool,
        keep_plain: bool,
    },
    Sync {
        dry_run: bool,
        /// Restore names missing locally without asking.
        yes: bool,
    },
    /// Forces remote -> local; `None` = every remote item (`--all`).
    Restore {
        name: Option<String>,
    },
    Op(OpCmd),
    Help,
}

/// A stored name: non-empty, at most 255 bytes, no `/`, NUL or newline, no leading `.`.
pub fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && !s.starts_with('.') && !s.contains(['/', '\0', '\n'])
}

fn usage<T>(m: impl Into<String>) -> Result<T, Usage> {
    Err(Usage(m.into()))
}

fn name(s: &str) -> Result<String, Usage> {
    if name_ok(s) {
        Ok(s.to_string())
    } else {
        usage(format!("invalid name {s:?}"))
    }
}

fn target(s: &str) -> Result<String, Usage> {
    if WORDS.contains(&s) {
        return usage(format!("{s:?} is a subcommand word; pick another name"));
    }
    name(s)
}

/// Splits `args` into positionals and known flags; unknown flags are errors.
fn split<'a>(args: &'a [String], flags: &[&str]) -> Result<(Vec<&'a str>, Vec<&'a str>), Usage> {
    let (mut pos, mut fl) = (vec![], vec![]);
    for a in args {
        if flags.contains(&a.as_str()) {
            fl.push(a.as_str());
        } else if a.starts_with("--") {
            return usage(format!("unknown option {a}"));
        } else {
            pos.push(a.as_str());
        }
    }
    Ok((pos, fl))
}

pub fn parse(args: &[String]) -> Result<Command, Usage> {
    let Some(first) = args.first() else {
        return Ok(Command::Pick);
    };
    let rest = &args[1..];
    let one = |rest: &[String]| -> Result<String, Usage> {
        match rest {
            [n] => name(n),
            _ => usage(format!("{first}: expected one name")),
        }
    };
    match first.as_str() {
        "--help" | "-h" | "help" => Ok(Command::Help),
        "use" => Ok(Command::Use(one(rest)?)),
        "new" => {
            let mut from = None;
            let mut pos = vec![];
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                if a == "--from" {
                    let Some(v) = it.next() else {
                        return usage("--from needs a file or -");
                    };
                    from = Some(if v == "-" {
                        FromSrc::Stdin
                    } else {
                        FromSrc::File(v.clone())
                    });
                } else if a.starts_with("--") {
                    return usage(format!("unknown option {a}"));
                } else {
                    pos.push(a.as_str());
                }
            }
            match pos[..] {
                [n] => Ok(Command::New {
                    name: target(n)?,
                    from,
                }),
                _ => usage("new: expected one name"),
            }
        }
        "edit" => match rest {
            [] => Ok(Command::Edit(None)),
            _ => Ok(Command::Edit(Some(one(rest)?))),
        },
        "rm" => Ok(Command::Rm(one(rest)?)),
        "mv" => match rest {
            [a, b] => Ok(Command::Mv(name(a)?, target(b)?)),
            _ => usage("mv: expected <old> <new>"),
        },
        "ls" if rest.is_empty() => Ok(Command::Ls),
        "ls" => usage("ls takes no arguments"),
        "show" => {
            let (pos, fl) = split(rest, &["--reveal"])?;
            match pos[..] {
                [n] => Ok(Command::Show {
                    name: name(n)?,
                    reveal: !fl.is_empty(),
                }),
                _ => usage("show: expected one name"),
            }
        }
        "decrypt" => Ok(Command::Decrypt(one(rest)?)),
        "exec" => {
            let Some(i) = rest.iter().position(|a| a == "--") else {
                return usage("exec: expected <name>... -- <cmd>...");
            };
            let names = rest[..i]
                .iter()
                .map(|n| name(n))
                .collect::<Result<Vec<_>, _>>()?;
            let cmd = rest[i + 1..].to_vec();
            if names.is_empty() || cmd.is_empty() {
                return usage("exec: expected <name>... -- <cmd>...");
            }
            Ok(Command::Exec { names, cmd })
        }
        "key" => parse_key(rest),
        "lock" if rest.is_empty() => Ok(Command::Lock),
        "lock" => usage("lock takes no arguments"),
        "migrate" => {
            let (pos, fl) = split(rest, &["--dry-run", "--keep-plain"])?;
            if !pos.is_empty() {
                return usage("migrate takes no names");
            }
            Ok(Command::Migrate {
                dry_run: fl.contains(&"--dry-run"),
                keep_plain: fl.contains(&"--keep-plain"),
            })
        }
        "sync" => {
            let (pos, fl) = split(rest, &["--dry-run", "--yes"])?;
            if !pos.is_empty() {
                return usage("sync takes no names");
            }
            Ok(Command::Sync {
                dry_run: fl.contains(&"--dry-run"),
                yes: fl.contains(&"--yes"),
            })
        }
        "restore" => {
            let (pos, fl) = split(rest, &["--all"])?;
            match (pos.as_slice(), fl.is_empty()) {
                ([], false) => Ok(Command::Restore { name: None }),
                ([n], true) => Ok(Command::Restore {
                    name: Some(name(n)?),
                }),
                _ => usage("restore: expected <name> or --all"),
            }
        }
        "op" if !rest.is_empty() => parse_op(rest),
        n if n.starts_with('-') => usage(format!("unknown option {n:?}")),
        n if rest.is_empty() => Ok(Command::Use(name(n)?)),
        n => usage(format!("unknown subcommand {n:?}")),
    }
}

fn parse_op(rest: &[String]) -> Result<Command, Usage> {
    let args = &rest[1..];
    let o = match rest[0].as_str() {
        "setup" => {
            let (mut vault, mut account, mut no_key) = (None, None, false);
            let mut it = args.iter();
            while let Some(a) = it.next() {
                let slot = match a.as_str() {
                    "--no-key" => {
                        no_key = true;
                        continue;
                    }
                    "--vault" => &mut vault,
                    "--account" => &mut account,
                    _ => return usage(format!("op setup: unexpected {a:?}")),
                };
                match it.next() {
                    Some(v) if !v.is_empty() && !v.starts_with("--") && slot.is_none() => {
                        *slot = Some(v.clone())
                    }
                    _ => return usage(format!("op setup: {a} needs one value")),
                }
            }
            OpCmd::Setup {
                vault,
                account,
                no_key,
            }
        }
        "status" if args.is_empty() => OpCmd::Status { remote: false },
        "status" if args == ["--remote"] => OpCmd::Status { remote: true },
        "off" if args.is_empty() => OpCmd::Off,
        "status" => return usage("op status: only --remote is accepted"),
        "off" => return usage(format!("op {} takes no arguments", rest[0])),
        other => return usage(format!("op: unknown subcommand {other:?}")),
    };
    Ok(Command::Op(o))
}

/// `[<opt> <value>] [--passphrase-stdin]` in any order.
fn opt_flags(args: &[String], opt: &str, msg: &str) -> Result<(Option<String>, bool), Usage> {
    let (mut val, mut stdin) = (None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--passphrase-stdin" {
            stdin = true;
        } else if a == opt && val.is_none() {
            val = Some(it.next().ok_or_else(|| Usage(msg.into()))?.clone());
        } else {
            return usage(msg);
        }
    }
    Ok((val, stdin))
}

fn parse_key(rest: &[String]) -> Result<Command, Usage> {
    let Some(sub) = rest.first() else {
        return usage("key: expected init|status|keyring|export|import|passwd|rotate|store");
    };
    let args = &rest[1..];
    let k = match sub.as_str() {
        "init" => {
            let (pos, fl) = split(args, &["--no-keyring", "--passphrase-stdin"])?;
            if !pos.is_empty() {
                return usage("key init takes no names");
            }
            KeyCmd::Init {
                no_keyring: fl.contains(&"--no-keyring"),
                passphrase_stdin: fl.contains(&"--passphrase-stdin"),
            }
        }
        "keyring" => match args {
            [v] if v == "on" => KeyCmd::Keyring(true),
            [v] if v == "off" => KeyCmd::Keyring(false),
            _ => return usage("key keyring: expected on|off"),
        },
        "export" => {
            let (opt, stdin) = opt_flags(args, "--out", "key export: expected [--out <file>]")?;
            KeyCmd::Export {
                out: opt,
                passphrase_stdin: stdin,
            }
        }
        "import" => {
            let (opt, stdin) = opt_flags(args, "--from", "key import: expected --from <file>")?;
            let Some(from) = opt else {
                return usage("key import: expected --from <file>");
            };
            KeyCmd::Import {
                from,
                passphrase_stdin: stdin,
            }
        }
        "passwd" => {
            let (pos, fl) = split(args, &["--passphrase-stdin"])?;
            if !pos.is_empty() {
                return usage("key passwd takes no names");
            }
            KeyCmd::Passwd {
                passphrase_stdin: !fl.is_empty(),
            }
        }
        "status" if args.is_empty() => KeyCmd::Status,
        "rotate" => {
            let (pos, fl) = split(args, &["--passphrase-stdin"])?;
            if !pos.is_empty() {
                return usage("key rotate takes no names");
            }
            KeyCmd::Rotate {
                passphrase_stdin: !fl.is_empty(),
            }
        }
        "store" => match args {
            [] => KeyCmd::Store { op: false },
            [f] if f == "--op" => KeyCmd::Store { op: true },
            _ => return usage("key store: expected [--op]"),
        },
        other => return usage(format!("key: unknown subcommand {other:?}")),
    };
    Ok(Command::Key(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Command, Usage> {
        parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }
    fn s(x: &str) -> String {
        x.to_string()
    }

    #[test]
    fn parses() {
        use Command::*;
        let cases: Vec<(Vec<&str>, Command)> = vec![
            (vec![], Pick),
            (vec!["prod"], Use(s("prod"))),
            (vec!["use", "new"], Use(s("new"))),
            (vec!["use", "ls"], Use(s("ls"))),
            (vec!["bad name"], Use(s("bad name"))),
            (
                vec!["new", "x"],
                New {
                    name: s("x"),
                    from: None,
                },
            ),
            (
                vec!["new", "x", "--from", "-"],
                New {
                    name: s("x"),
                    from: Some(FromSrc::Stdin),
                },
            ),
            (
                vec!["new", "x", "--from", "f"],
                New {
                    name: s("x"),
                    from: Some(FromSrc::File(s("f"))),
                },
            ),
            (vec!["edit"], Edit(None)),
            (vec!["edit", "x"], Edit(Some(s("x")))),
            (vec!["rm", "x"], Rm(s("x"))),
            (vec!["mv", "a", "b"], Mv(s("a"), s("b"))),
            (vec!["ls"], Ls),
            (
                vec!["show", "x", "--reveal"],
                Show {
                    name: s("x"),
                    reveal: true,
                },
            ),
            (
                vec!["show", "x"],
                Show {
                    name: s("x"),
                    reveal: false,
                },
            ),
            (vec!["decrypt", "x"], Decrypt(s("x"))),
            (
                vec!["exec", "a", "b", "--", "env"],
                Exec {
                    names: vec![s("a"), s("b")],
                    cmd: vec![s("env")],
                },
            ),
            (
                vec!["key", "init", "--no-keyring", "--passphrase-stdin"],
                Key(KeyCmd::Init {
                    no_keyring: true,
                    passphrase_stdin: true,
                }),
            ),
            (vec!["key", "keyring", "off"], Key(KeyCmd::Keyring(false))),
            (
                vec!["key", "export", "--out", "f"],
                Key(KeyCmd::Export {
                    out: Some(s("f")),
                    passphrase_stdin: false,
                }),
            ),
            (
                vec!["key", "import", "--passphrase-stdin", "--from", "f"],
                Key(KeyCmd::Import {
                    from: s("f"),
                    passphrase_stdin: true,
                }),
            ),
            (
                vec!["key", "passwd"],
                Key(KeyCmd::Passwd {
                    passphrase_stdin: false,
                }),
            ),
            (vec!["key", "status"], Key(KeyCmd::Status)),
            (
                vec!["key", "rotate"],
                Key(KeyCmd::Rotate {
                    passphrase_stdin: false,
                }),
            ),
            (
                vec!["key", "rotate", "--passphrase-stdin"],
                Key(KeyCmd::Rotate {
                    passphrase_stdin: true,
                }),
            ),
            (
                vec!["key", "store", "--op"],
                Key(KeyCmd::Store { op: true }),
            ),
            (vec!["lock"], Lock),
            (
                vec!["migrate", "--dry-run", "--keep-plain"],
                Migrate {
                    dry_run: true,
                    keep_plain: true,
                },
            ),
            (vec!["help"], Help),
            (vec!["--help"], Help),
            (
                vec!["sync", "--dry-run"],
                Sync {
                    dry_run: true,
                    yes: false,
                },
            ),
            (
                vec!["sync", "--yes"],
                Sync {
                    dry_run: false,
                    yes: true,
                },
            ),
            (vec!["restore", "--all"], Restore { name: None }),
            (
                vec!["restore", "prod"],
                Restore {
                    name: Some(s("prod")),
                },
            ),
            (
                vec!["op", "setup"],
                Op(OpCmd::Setup {
                    vault: None,
                    account: None,
                    no_key: false,
                }),
            ),
            (
                vec!["op", "setup", "--no-key", "--account", "a", "--vault", "v"],
                Op(OpCmd::Setup {
                    vault: Some(s("v")),
                    account: Some(s("a")),
                    no_key: true,
                }),
            ),
            (vec!["op", "status"], Op(OpCmd::Status { remote: false })),
            (
                vec!["op", "status", "--remote"],
                Op(OpCmd::Status { remote: true }),
            ),
            (vec!["op", "off"], Op(OpCmd::Off)),
            (vec!["op"], Use(s("op"))),
        ];
        for (args, want) in cases {
            assert_eq!(p(&args), Ok(want), "{args:?}");
        }
    }

    #[test]
    fn usage_errors() {
        for args in [
            vec!["new"],
            vec!["mv", "a"],
            vec!["exec", "a"],
            vec!["key", "bogus"],
            vec!["new", "ls"],
            vec!["mv", "a", "ls"],
            vec!["new", ".x"],
            vec!["op", "bogus"],
            vec!["op", "setup", "--vault"],
            vec!["op", "setup", "--vault", "a", "--vault", "b"],
            vec!["op", "setup", "x"],
            vec!["op", "status", "x"],
            vec!["new", "op"],
            vec!["restore"],
            vec!["restore", "a", "--all"],
            vec!["restore", "a", "b"],
        ] {
            assert!(matches!(p(&args), Err(Usage(_))), "{args:?}");
        }
    }

    #[test]
    fn words_cover_every_subcommand() {
        for w in [
            "use", "new", "edit", "rm", "mv", "ls", "show", "decrypt", "exec", "key", "lock",
            "migrate", "help", "sync", "restore", "op",
        ] {
            assert!(WORDS.contains(&w), "{w}");
        }
    }

    #[test]
    fn names() {
        for ok in ["prod", "a.b-c_d", "a b", "ls", &"a".repeat(255)] {
            assert!(name_ok(ok), "{ok}");
        }
        for bad in ["", ".hidden", "a/b", "a\nb", "a\0b", &"a".repeat(256)] {
            assert!(!name_ok(bad), "{bad:?}");
        }
    }
}
