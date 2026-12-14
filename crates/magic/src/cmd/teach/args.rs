//! Raw args → [`Action`] (own parser, no clap) and the usage text. Pure.

use std::path::PathBuf;

use super::types::Section;

pub const USAGE: &str = "usage: magic teach <tool>[@market] [--section vars|auth|tasks|gotchas|output|commands|endpoints]
       magic teach list | search <q> | lint [file] | trust [--revoke] | agent | guide | -h|--help
       magic teach marketplace add <git-url|owner/repo> [--name N] [--ref R] [--yes] | list | remove <name>
       magic teach install <tool>[@market][#<sha40>] [--yes] | update [tool] [--yes] | remove <tool>[@market]
       magic teach index [dir]
       magic teach new <tool> --from-help [--depth 1|2] | --from-openapi <file|-> [--tag T]
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Show {
        tool: String,
        market: Option<String>,
        section: Option<Section>,
    },
    List,
    Search(String),
    Lint(Option<PathBuf>),
    Trust {
        revoke: bool,
    },
    Agent,
    Guide,
    Help,
    MarketAdd {
        url: String,
        name: Option<String>,
        git_ref: Option<String>,
        yes: bool,
    },
    MarketList,
    MarketRemove(String),
    Install {
        spec: String,
        yes: bool,
    },
    Update {
        tool: Option<String>,
        yes: bool,
    },
    Remove(String),
    Index(Option<PathBuf>),
    NewFromHelp {
        tool: String,
        depth: u8,
    },
    NewFromOpenapi {
        tool: String,
        file: String,
        tag: Option<String>,
    },
}

/// `Err(msg)` = usage error (exit 2). An empty `args` is an error too (bare `teach`).
pub fn parse(args: &[String]) -> Result<Action, String> {
    let Some(first) = args.first() else {
        return Err("missing command".into());
    };
    let rest = &args[1..];
    match first.as_str() {
        "-h" | "--help" => no_more(rest, Action::Help),
        "list" => no_more(rest, Action::List),
        "agent" => no_more(rest, Action::Agent),
        "guide" => no_more(rest, Action::Guide),
        "search" => {
            let (pos, _) = scan(rest, &[])?;
            Ok(Action::Search(one(&pos, "search", "<q>")?))
        }
        "lint" => {
            let (pos, _) = scan(rest, &[])?;
            match pos.as_slice() {
                [] => Ok(Action::Lint(None)),
                [f] => Ok(Action::Lint(Some(PathBuf::from(f)))),
                _ => Err("lint: too many arguments".into()),
            }
        }
        "trust" => {
            let (pos, fl) = scan(rest, &[("--revoke", false)])?;
            no_pos(&pos, "trust")?;
            Ok(Action::Trust {
                revoke: has(&fl, "--revoke"),
            })
        }
        "marketplace" => marketplace(rest),
        "install" => {
            let (pos, fl) = scan(rest, &[("--yes", false)])?;
            Ok(Action::Install {
                spec: one(&pos, "install", "<tool>")?,
                yes: has(&fl, "--yes"),
            })
        }
        "update" => {
            let (pos, fl) = scan(rest, &[("--yes", false)])?;
            if pos.len() > 1 {
                return Err("update: too many arguments".into());
            }
            Ok(Action::Update {
                tool: pos.first().cloned(),
                yes: has(&fl, "--yes"),
            })
        }
        "remove" => {
            let (pos, _) = scan(rest, &[])?;
            Ok(Action::Remove(one(&pos, "remove", "<tool>")?))
        }
        "index" => {
            let (pos, _) = scan(rest, &[])?;
            if pos.len() > 1 {
                return Err("index: too many arguments".into());
            }
            Ok(Action::Index(pos.first().map(PathBuf::from)))
        }
        "new" => new(rest),
        f if f.starts_with('-') => Err(format!("unknown flag {f}")),
        _ => show(args),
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
        let val = if *takes {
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
        flags.push((name.to_string(), val));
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
    if pos.is_empty() {
        Ok(())
    } else {
        Err(format!("{cmd}: unexpected argument {}", pos[0]))
    }
}

fn no_more(rest: &[String], a: Action) -> Result<Action, String> {
    match rest.first() {
        None => Ok(a),
        Some(x) => Err(format!("unexpected argument {x}")),
    }
}

fn marketplace(rest: &[String]) -> Result<Action, String> {
    let Some((sub, rest)) = rest.split_first() else {
        return Err("marketplace: missing add|list|remove".into());
    };
    match sub.as_str() {
        "add" => {
            let (pos, fl) = scan(rest, &[("--name", true), ("--ref", true), ("--yes", false)])?;
            Ok(Action::MarketAdd {
                url: one(&pos, "marketplace add", "<git-url|owner/repo>")?,
                name: val(&fl, "--name"),
                git_ref: val(&fl, "--ref"),
                yes: has(&fl, "--yes"),
            })
        }
        "list" => {
            let (pos, _) = scan(rest, &[])?;
            no_pos(&pos, "marketplace list")?;
            Ok(Action::MarketList)
        }
        "remove" => {
            let (pos, _) = scan(rest, &[])?;
            Ok(Action::MarketRemove(one(
                &pos,
                "marketplace remove",
                "<name>",
            )?))
        }
        o => Err(format!("marketplace: unknown subcommand {o}")),
    }
}

fn new(rest: &[String]) -> Result<Action, String> {
    let (pos, fl) = scan(
        rest,
        &[
            ("--from-help", false),
            ("--depth", true),
            ("--from-openapi", true),
            ("--tag", true),
        ],
    )?;
    let tool = one(&pos, "new", "<tool>")?;
    match (has(&fl, "--from-help"), val(&fl, "--from-openapi")) {
        (true, None) => {
            if has(&fl, "--tag") {
                return Err("new: --tag goes with --from-openapi".into());
            }
            let depth = match val(&fl, "--depth").as_deref() {
                None | Some("1") => 1,
                Some("2") => 2,
                Some(d) => return Err(format!("new: --depth must be 1 or 2, got {d}")),
            };
            Ok(Action::NewFromHelp { tool, depth })
        }
        (false, Some(file)) => {
            if has(&fl, "--depth") {
                return Err("new: --depth goes with --from-help".into());
            }
            Ok(Action::NewFromOpenapi {
                tool,
                file,
                tag: val(&fl, "--tag"),
            })
        }
        (true, Some(_)) => Err("new: --from-help and --from-openapi exclude each other".into()),
        (false, None) => Err("new: need --from-help or --from-openapi <file|->".into()),
    }
}

fn show(args: &[String]) -> Result<Action, String> {
    let (pos, fl) = scan(
        args,
        &[("--section", true), ("-h", false), ("--help", false)],
    )?;
    if has(&fl, "-h") || has(&fl, "--help") {
        return Ok(Action::Help);
    }
    let spec = one(&pos, "show", "<tool>")?;
    let (tool, market) = match spec.split_once('@') {
        Some((t, m)) if !t.is_empty() && !m.is_empty() => (t.to_string(), Some(m.to_string())),
        Some(_) => return Err(format!("bad tool spec {spec}")),
        None => (spec, None),
    };
    let section = match val(&fl, "--section") {
        None => None,
        Some(s) => Some(Section::parse(&s).ok_or_else(|| format!("unknown section {s}"))?),
    };
    Ok(Action::Show {
        tool,
        market,
        section,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Action, String> {
        let v: Vec<String> = s.split_whitespace().map(String::from).collect();
        parse(&v)
    }

    fn show_of(tool: &str, market: Option<&str>, section: Option<Section>) -> Action {
        Action::Show {
            tool: tool.into(),
            market: market.map(Into::into),
            section,
        }
    }

    #[test]
    fn show_forms() {
        assert_eq!(p("auth0"), Ok(show_of("auth0", None, None)));
        assert_eq!(p("auth0@acme"), Ok(show_of("auth0", Some("acme"), None)));
        assert_eq!(
            p("auth0 --section vars"),
            Ok(show_of("auth0", None, Some(Section::Vars)))
        );
        assert_eq!(
            p("x --section=endpoints"),
            Ok(show_of("x", None, Some(Section::Endpoints)))
        );
        for s in ["vars", "auth", "tasks", "gotchas", "output", "commands"] {
            assert!(p(&format!("x --section {s}")).is_ok(), "{s}");
        }
    }

    #[test]
    fn simple_commands() {
        assert_eq!(p("list"), Ok(Action::List));
        assert_eq!(p("agent"), Ok(Action::Agent));
        assert_eq!(p("guide"), Ok(Action::Guide));
        assert_eq!(p("-h"), Ok(Action::Help));
        assert_eq!(p("--help"), Ok(Action::Help));
        assert_eq!(p("x -h"), Ok(Action::Help));
        assert_eq!(p("search foo"), Ok(Action::Search("foo".into())));
        assert_eq!(p("lint"), Ok(Action::Lint(None)));
        assert_eq!(
            p("lint a.toml"),
            Ok(Action::Lint(Some(PathBuf::from("a.toml"))))
        );
        assert_eq!(p("trust"), Ok(Action::Trust { revoke: false }));
        assert_eq!(p("trust --revoke"), Ok(Action::Trust { revoke: true }));
        assert_eq!(p("index"), Ok(Action::Index(None)));
        assert_eq!(p("index d"), Ok(Action::Index(Some(PathBuf::from("d")))));
        assert_eq!(p("remove t@m"), Ok(Action::Remove("t@m".into())));
    }

    #[test]
    fn market_install_update() {
        assert_eq!(
            p("marketplace add o/r --name n --ref v1 --yes"),
            Ok(Action::MarketAdd {
                url: "o/r".into(),
                name: Some("n".into()),
                git_ref: Some("v1".into()),
                yes: true
            })
        );
        assert_eq!(
            p("marketplace add o/r"),
            Ok(Action::MarketAdd {
                url: "o/r".into(),
                name: None,
                git_ref: None,
                yes: false
            })
        );
        assert_eq!(p("marketplace list"), Ok(Action::MarketList));
        assert_eq!(
            p("marketplace remove m"),
            Ok(Action::MarketRemove("m".into()))
        );
        assert_eq!(
            p("install t@m#abc --yes"),
            Ok(Action::Install {
                spec: "t@m#abc".into(),
                yes: true
            })
        );
        assert_eq!(
            p("update"),
            Ok(Action::Update {
                tool: None,
                yes: false
            })
        );
        assert_eq!(
            p("update t --yes"),
            Ok(Action::Update {
                tool: Some("t".into()),
                yes: true
            })
        );
    }

    #[test]
    fn new_forms() {
        assert_eq!(
            p("new t --from-help"),
            Ok(Action::NewFromHelp {
                tool: "t".into(),
                depth: 1
            })
        );
        assert_eq!(
            p("new t --from-help --depth 2"),
            Ok(Action::NewFromHelp {
                tool: "t".into(),
                depth: 2
            })
        );
        assert_eq!(
            p("new t --from-openapi - --tag pets"),
            Ok(Action::NewFromOpenapi {
                tool: "t".into(),
                file: "-".into(),
                tag: Some("pets".into())
            })
        );
    }

    #[test]
    fn usage_errors() {
        for bad in [
            "",
            "--bogus",
            "x --bogus",
            "x y",
            "x --section",
            "x --section nope",
            "x@ ",
            "@m",
            "list extra",
            "agent now",
            "guide now",
            "guide --help x",
            "-h extra",
            "search",
            "search a b",
            "lint a b",
            "trust --bogus",
            "trust x",
            "marketplace",
            "marketplace nope",
            "marketplace add",
            "marketplace add a --name",
            "marketplace remove",
            "install",
            "install a b",
            "update a b",
            "remove",
            "index a b",
            "new",
            "new t",
            "new t --from-help --depth 3",
            "new t --from-help --from-openapi f",
            "new t --from-help --tag x",
            "new t --from-openapi f --depth 1",
            "new t --from-openapi",
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }
}
