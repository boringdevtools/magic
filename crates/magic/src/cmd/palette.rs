//! `magic palette` (`pal`): command palette front door. The GUI is the companion binary
//! `magic-palette`; this side talks to its socket, runs `query` without a UI, and manages
//! plugins and marketplaces. Plan: docs/plans/palette-3-plan.md (decisions: palette-2-eval.md).
//! Exit codes: 0 ok, 1 error, 2 usage, 4 integrity (lock / sha mismatch).
//! Owner: T0.2 (parse, frozen subcommand list); bodies: T1.3 (client), T1.8 (query, doctor),
//! T3.2 (marketplace, plugin).
mod add;
pub(crate) mod client;
mod consent;
pub(crate) mod doctor;
pub(crate) mod github;
mod market;
mod plugin_cli;
pub(super) mod theme;
pub(crate) mod usage;

use anyhow::Result;

pub const USAGE: &str = "usage: magic palette <command>   (alias: pal)

  toggle | show | hide | quit      control the palette daemon (started on demand)
  daemon                           run magic-palette in the foreground
  open <plugin.view>               open a plugin view (e.g. kaihuman.braindump)
  edit <file> [--title T] [--wait] edit a file in the built-in editor (--wait: until closed)
  query [--mode m] [--json] [--plugins[=all]] <text>
                                   run a query without the UI, print the rows
                                   (--plugins: + declarative plugins; =all also runs exec ones)
  marketplace add <url> [--name N] [--ref R] | list | remove <name>
  plugin add <owner/repo>[:<plugin>] [--name N] [--ref R] [--no-restart]
                                   one step: add the marketplace, install, enable, restart the daemon
  plugin install <name> | update [name] | remove <name> | enable <name> | disable <name>
  plugin list | lint [dir] | run <name> -- <argv…>
  usage setup [--account NAME=PATH]… [--force] | status
                                   Claude profiles (`>u`, `>c`): find sign-ins, write claude.toml
  github status [--sync] [--notify] [--waybar|--json] | open
                                   PRs ready for your approval (`>pr`, github.toml; needs gh)
  theme list | set <name>          cascivo themes (or auto); a running palette follows
  demo [--theme T] [--script F]    offline mock palette with sample data (magic-palette --mock)

Exit codes: 0 ok, 1 error, 2 usage, 4 integrity (lock or sha256 mismatch).";

/// `open` target of `github open`: the daemon opens built-in mode `github` for `magic.<id>`.
pub const GITHUB_VIEW: &str = "magic.github";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Toggle,
    Show,
    Hide,
    Quit,
    Daemon,
    Open(String),
    Edit {
        path: String,
        title: Option<String>,
        wait: bool,
    },
    Query {
        mode: Option<String>,
        json: bool,
        /// `--plugins` (declarative) or `--plugins=all`.
        plugins: Option<String>,
        text: String,
    },
    MarketAdd {
        url: String,
        name: Option<String>,
        git_ref: Option<String>,
    },
    MarketList,
    MarketRemove(String),
    PluginAdd {
        /// `owner/repo[:plugin]` (any marketplace URL).
        spec: String,
        name: Option<String>,
        git_ref: Option<String>,
        restart: bool,
    },
    PluginInstall(String),
    PluginUpdate(Option<String>),
    PluginRemove(String),
    PluginEnable(String),
    PluginDisable(String),
    PluginList,
    PluginLint(Option<String>),
    PluginRun {
        name: String,
        argv: Vec<String>,
    },
    UsageSetup {
        accounts: Vec<String>,
        force: bool,
    },
    UsageStatus,
    GithubStatus {
        sync: bool,
        notify: bool,
        format: github::Format,
    },
    ThemeList,
    ThemeSet(String),
    /// Arguments after `demo`, passed to `magic-palette --mock`.
    Demo(Vec<String>),
    Help,
}

fn one(rest: &[String], what: &str) -> Result<String, String> {
    match rest {
        [x] if !x.starts_with('-') => Ok(x.clone()),
        _ => Err(format!("want one {what}")),
    }
}

fn opt(rest: &[String], what: &str) -> Result<Option<String>, String> {
    match rest {
        [] => Ok(None),
        _ => one(rest, what).map(Some),
    }
}

/// Parse `magic palette` arguments. `Err` = usage error (exit 2).
pub fn parse(args: &[String]) -> Result<Action, String> {
    let Some((cmd, rest)) = args.split_first() else {
        return Ok(Action::Help);
    };
    let none = |a: Action| {
        if rest.is_empty() {
            Ok(a)
        } else {
            Err(format!("{cmd} takes no arguments"))
        }
    };
    match cmd.as_str() {
        "-h" | "--help" | "help" => Ok(Action::Help),
        "toggle" => none(Action::Toggle),
        "show" => none(Action::Show),
        "hide" => none(Action::Hide),
        "quit" => none(Action::Quit),
        "daemon" => none(Action::Daemon),
        "open" => one(rest, "view (plugin.view)").map(Action::Open),
        "edit" => {
            let (mut path, mut title, mut wait) = (None, None, false);
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--wait" | "-w" => wait = true,
                    "--title" => title = Some(it.next().ok_or("--title needs a value")?.clone()),
                    f if f.starts_with('-') && f != "-" => {
                        return Err(format!("unknown flag {f}"));
                    }
                    _ if path.is_some() => return Err("edit takes one file".into()),
                    _ => path = Some(a.clone()),
                }
            }
            let path = path.ok_or("want one file")?;
            Ok(Action::Edit { path, title, wait })
        }
        "query" => {
            let (mut mode, mut json, mut words) = (None, false, Vec::new());
            let mut plugins = None;
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--json" => json = true,
                    "--plugins" => plugins = Some(String::new()),
                    "--plugins=all" => plugins = Some("all".into()),
                    p if p.starts_with("--plugins=") => {
                        return Err(format!("{p}: want --plugins or --plugins=all"));
                    }
                    "--mode" => mode = Some(it.next().ok_or("--mode needs a value")?.clone()),
                    "--" => words.extend(it.by_ref().cloned()),
                    f if f.starts_with("--") => return Err(format!("unknown flag {f}")),
                    _ => words.push(a.clone()),
                }
            }
            Ok(Action::Query {
                mode,
                json,
                plugins,
                text: words.join(" "),
            })
        }
        "marketplace" => match rest.split_first() {
            Some((s, r)) if s == "add" => {
                let (mut url, mut name, mut git_ref) = (None, None, None);
                let mut it = r.iter();
                while let Some(a) = it.next() {
                    match a.as_str() {
                        "--name" => name = Some(it.next().ok_or("--name needs a value")?.clone()),
                        "--ref" => git_ref = Some(it.next().ok_or("--ref needs a value")?.clone()),
                        f if f.starts_with('-') => return Err(format!("unknown flag {f}")),
                        _ if url.is_some() => return Err("marketplace add takes one url".into()),
                        _ => url = Some(a.clone()),
                    }
                }
                let url = url.ok_or("want one url")?;
                Ok(Action::MarketAdd { url, name, git_ref })
            }
            Some((s, r)) if s == "list" && r.is_empty() => Ok(Action::MarketList),
            Some((s, r)) if s == "remove" => one(r, "name").map(Action::MarketRemove),
            _ => Err("marketplace add <url> [--name N] [--ref R] | list | remove <name>".into()),
        },
        "plugin" => {
            let Some((s, r)) = rest.split_first() else {
                return Err("plugin needs a subcommand".into());
            };
            match s.as_str() {
                "add" => {
                    let (mut spec, mut name, mut git_ref, mut restart) = (None, None, None, true);
                    let mut it = r.iter();
                    while let Some(a) = it.next() {
                        match a.as_str() {
                            "--name" => {
                                name = Some(it.next().ok_or("--name needs a value")?.clone());
                            }
                            "--ref" => {
                                git_ref = Some(it.next().ok_or("--ref needs a value")?.clone());
                            }
                            "--no-restart" => restart = false,
                            f if f.starts_with('-') => return Err(format!("unknown flag {f}")),
                            _ if spec.is_some() => return Err("plugin add takes one spec".into()),
                            _ => spec = Some(a.clone()),
                        }
                    }
                    let spec = spec.ok_or("want <owner/repo>[:<plugin>]")?;
                    Ok(Action::PluginAdd {
                        spec,
                        name,
                        git_ref,
                        restart,
                    })
                }
                "install" => one(r, "plugin name").map(Action::PluginInstall),
                "update" => opt(r, "plugin name").map(Action::PluginUpdate),
                "remove" => one(r, "plugin name").map(Action::PluginRemove),
                "enable" => one(r, "plugin name").map(Action::PluginEnable),
                "disable" => one(r, "plugin name").map(Action::PluginDisable),
                "list" if r.is_empty() => Ok(Action::PluginList),
                "lint" => opt(r, "dir").map(Action::PluginLint),
                "run" => match r {
                    [name, dd, argv @ ..] if dd == "--" => Ok(Action::PluginRun {
                        name: name.clone(),
                        argv: argv.to_vec(),
                    }),
                    [name] => Ok(Action::PluginRun {
                        name: name.clone(),
                        argv: Vec::new(),
                    }),
                    _ => Err("plugin run <name> -- <argv…>".into()),
                },
                other => Err(format!("unknown plugin subcommand {other:?}")),
            }
        }
        "usage" => match rest.split_first() {
            Some((s, r)) if s == "status" && r.is_empty() => Ok(Action::UsageStatus),
            Some((s, r)) if s == "setup" => {
                let (mut accounts, mut force) = (Vec::new(), false);
                let mut it = r.iter();
                while let Some(a) = it.next() {
                    match a.as_str() {
                        "--force" => force = true,
                        "--account" => {
                            let v = it.next().ok_or("--account needs NAME=PATH")?;
                            usage::parse_account_flag(v)?;
                            accounts.push(v.clone());
                        }
                        f => return Err(format!("unknown argument {f}")),
                    }
                }
                Ok(Action::UsageSetup { accounts, force })
            }
            _ => Err("usage setup [--account NAME=PATH]… [--force] | status".into()),
        },
        "github" => match rest.split_first() {
            Some((s, r)) if s == "open" && r.is_empty() => Ok(Action::Open(GITHUB_VIEW.into())),
            Some((s, r)) if s == "status" => {
                let (mut sync, mut notify, mut format) = (false, false, github::Format::Plain);
                for a in r {
                    match a.as_str() {
                        "--sync" => sync = true,
                        "--notify" => notify = true,
                        "--waybar" if format == github::Format::Plain => {
                            format = github::Format::Waybar
                        }
                        "--json" if format == github::Format::Plain => {
                            format = github::Format::Json
                        }
                        "--waybar" | "--json" => return Err("pick one of --waybar, --json".into()),
                        f => return Err(format!("unknown argument {f}")),
                    }
                }
                Ok(Action::GithubStatus {
                    sync,
                    notify,
                    format,
                })
            }
            _ => Err("github status [--sync] [--notify] [--waybar|--json] | open".into()),
        },
        "theme" => match rest.split_first() {
            Some((s, r)) if s == "list" && r.is_empty() => Ok(Action::ThemeList),
            Some((s, r)) if s == "set" => one(r, "theme name").map(Action::ThemeSet),
            _ => Err("theme list | set <name>".into()),
        },
        "demo" => Ok(Action::Demo(rest.to_vec())),
        other => Err(format!("unknown command {other:?}")),
    }
}

/// `--yes` / `-y` for marketplace and plugin commands: removed before `parse` (only ahead of a `--`).
fn strip_yes(args: Vec<String>) -> (Vec<String>, bool) {
    if !matches!(
        args.first().map(String::as_str),
        Some("marketplace" | "plugin" | "usage")
    ) {
        return (args, false);
    }
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let mut yes = false;
    let out = args
        .into_iter()
        .enumerate()
        .filter(|(i, a)| {
            let y = *i < end && (a == "--yes" || a == "-y");
            yes |= y;
            !y
        })
        .map(|(_, a)| a)
        .collect();
    (out, yes)
}

pub fn run(mut args: Vec<String>) -> Result<()> {
    // `magic palette --debug <cmd>`: latency and auto-start lines on stderr (client commands).
    let debug = args.first().is_some_and(|a| a == "--debug");
    if debug {
        args.remove(0);
    }
    let (args, yes) = strip_yes(args);
    match parse(&args) {
        Ok(Action::Help) => {
            println!("{USAGE}");
            Ok(())
        }
        Ok(Action::Query {
            mode,
            json,
            plugins,
            text,
        }) => std::process::exit(client::query(
            mode.as_deref(),
            json,
            plugins.as_deref(),
            &text,
        )),
        Ok(
            a @ (Action::MarketAdd { .. }
            | Action::MarketList
            | Action::MarketRemove(_)
            | Action::PluginAdd { .. }
            | Action::PluginInstall(_)
            | Action::PluginUpdate(_)
            | Action::PluginRemove(_)
            | Action::PluginEnable(_)
            | Action::PluginDisable(_)
            | Action::PluginList
            | Action::PluginLint(_)
            | Action::PluginRun { .. }
            | Action::UsageSetup { .. }
            | Action::UsageStatus),
        ) => market::finish(market::dispatch(a, yes)),
        Ok(Action::GithubStatus {
            sync,
            notify,
            format,
        }) => std::process::exit(github::status(sync, format, notify)),
        Ok(Action::ThemeList) => market::finish(theme::list()),
        Ok(Action::ThemeSet(name)) => market::finish(theme::set_cmd(&name)),
        Ok(Action::Demo(rest)) => std::process::exit(client::demo(&rest)),
        Ok(a) if client::handles(&a) => {
            let code = client::run(&a, debug)?;
            std::process::exit(code);
        }
        Ok(a) => {
            eprintln!("palette: {a:?} is not implemented yet");
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("palette: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Action, String> {
        let v: Vec<String> = s.split_whitespace().map(String::from).collect();
        parse(&v)
    }

    #[test]
    fn parse_table() {
        use Action::*;
        let ok = [
            ("", Help),
            ("--help", Help),
            ("toggle", Toggle),
            ("show", Show),
            ("hide", Hide),
            ("quit", Quit),
            ("daemon", Daemon),
            ("open kaihuman.braindump", Open("kaihuman.braindump".into())),
            ("github open", Open("magic.github".into())),
            (
                "github status --sync --notify --waybar",
                GithubStatus {
                    sync: true,
                    notify: true,
                    format: github::Format::Waybar,
                },
            ),
            (
                "github status --json",
                GithubStatus {
                    sync: false,
                    notify: false,
                    format: github::Format::Json,
                },
            ),
            (
                "edit notes.md",
                Edit {
                    path: "notes.md".into(),
                    title: None,
                    wait: false,
                },
            ),
            (
                "edit --wait /tmp/COMMIT_EDITMSG --title Commit",
                Edit {
                    path: "/tmp/COMMIT_EDITMSG".into(),
                    title: Some("Commit".into()),
                    wait: true,
                },
            ),
            (
                "query --mode symbols --json arrow up",
                Query {
                    mode: Some("symbols".into()),
                    json: true,
                    plugins: None,
                    text: "arrow up".into(),
                },
            ),
            (
                "query -- --json",
                Query {
                    mode: None,
                    json: false,
                    plugins: None,
                    text: "--json".into(),
                },
            ),
            (
                "marketplace add acme/plugins",
                MarketAdd {
                    url: "acme/plugins".into(),
                    name: None,
                    git_ref: None,
                },
            ),
            (
                "marketplace add acme/plugins --name x --ref v1",
                MarketAdd {
                    url: "acme/plugins".into(),
                    name: Some("x".into()),
                    git_ref: Some("v1".into()),
                },
            ),
            ("marketplace list", MarketList),
            ("marketplace remove acme", MarketRemove("acme".into())),
            ("plugin install kaihuman", PluginInstall("kaihuman".into())),
            (
                "plugin add acme/plugins",
                PluginAdd {
                    spec: "acme/plugins".into(),
                    name: None,
                    git_ref: None,
                    restart: true,
                },
            ),
            (
                "plugin add acme/plugins:x --name n --ref v1 --no-restart",
                PluginAdd {
                    spec: "acme/plugins:x".into(),
                    name: Some("n".into()),
                    git_ref: Some("v1".into()),
                    restart: false,
                },
            ),
            ("usage status", UsageStatus),
            (
                "usage setup --account w=~/.c --force",
                UsageSetup {
                    accounts: vec!["w=~/.c".into()],
                    force: true,
                },
            ),
            ("plugin update", PluginUpdate(None)),
            (
                "plugin update kaihuman",
                PluginUpdate(Some("kaihuman".into())),
            ),
            ("plugin remove x", PluginRemove("x".into())),
            ("plugin enable x", PluginEnable("x".into())),
            ("plugin disable x", PluginDisable("x".into())),
            ("plugin list", PluginList),
            ("theme list", ThemeList),
            ("theme set midnight", ThemeSet("midnight".into())),
            ("demo", Demo(vec![])),
            (
                "demo --theme warm",
                Demo(vec!["--theme".into(), "warm".into()]),
            ),
            ("plugin lint", PluginLint(None)),
            ("plugin lint ./p", PluginLint(Some("./p".into()))),
            (
                "plugin run kaihuman -- login --paste",
                PluginRun {
                    name: "kaihuman".into(),
                    argv: vec!["login".into(), "--paste".into()],
                },
            ),
        ];
        for (input, want) in ok {
            assert_eq!(p(input), Ok(want), "{input}");
        }
        for bad in [
            "toggle now",
            "theme",
            "theme set",
            "theme list x",
            "open",
            "edit",
            "edit a b",
            "edit --title",
            "edit --nope a",
            "query --mode",
            "query --nope x",
            "marketplace",
            "marketplace add",
            "plugin",
            "plugin install",
            "plugin add",
            "plugin add a b",
            "plugin add --name",
            "usage",
            "usage setup --account nope",
            "usage setup --yes2",
            "usage status x",
            "github",
            "github open x",
            "github status --waybar --json",
            "github status --nope",
            "plugin frob x",
            "plugin run",
            "plugin run x login",
            "frobnicate",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }
}
