//! `magic-palette`: `daemon` | `query …` | `--plugin <name>` | `chrome-extension://…` (native host)
//! | `--mock …` (offline demo, `src/mock`) | `annotate …` (screenshot editor, `src/annotate`)
//! | `share-pick …` (xdph custom picker, `src/share_pick`) | `edit …` (text editor, `src/textedit`).
//! Owner: T1.7 (argv dispatch bodies), T4.9 (native host).

use std::process::ExitCode;

const USAGE: &str =
    "usage: magic-palette daemon [--debug] | query [--mode m] [--json] [--plugins[=all]] <text> | --plugin <name> | chrome-extension://<id>/
       magic-palette --mock [--theme <name>] [--script <file>] [--keep] [--debug]   (offline demo)
       magic-palette share-pick [--allow-token] [--list]   (xdph custom picker)
       magic-palette edit [--line N] [FILE[:LINE]]   (text editor)
       magic-palette annotate --in <png> --out <png> [--colors …] [--color N] [--tool rect|arrow] [--width px] [--action copy|save|both]
Normally started by `magic palette toggle`.";

/// What argv asks for.
#[derive(Debug, PartialEq, Eq)]
enum Run {
    Daemon {
        debug: bool,
    },
    Plugin(String),
    NativeHost(String),
    Query {
        mode: Option<String>,
        json: bool,
        plugins: magic_palette::query::Plugins,
        text: String,
    },
    Mock(magic_palette::mock::Options),
    Annotate(Vec<String>),
    SharePick(Vec<String>),
    Edit(Vec<String>),
    Help,
}

fn parse(args: &[String]) -> Result<Run, String> {
    match args {
        [] => Err("missing command".into()),
        [h] if h == "-h" || h == "--help" => Ok(Run::Help),
        [d, rest @ ..] if d == "daemon" => match rest {
            [] => Ok(Run::Daemon { debug: false }),
            [f] if f == "--debug" => Ok(Run::Daemon { debug: true }),
            _ => Err(format!("unexpected: {}", rest.join(" "))),
        },
        [q, rest @ ..] if q == "query" => {
            let (mode, json, plugins, text) = magic_palette::query::parse_args(rest)?;
            Ok(Run::Query {
                mode,
                json,
                plugins,
                text,
            })
        }
        [a, rest @ ..] if a == "annotate" => Ok(Run::Annotate(rest.to_vec())),
        [a, rest @ ..] if a == "share-pick" => Ok(Run::SharePick(rest.to_vec())),
        [e, rest @ ..] if e == "edit" => Ok(Run::Edit(rest.to_vec())),
        [p, name] if p == "--plugin" => Ok(Run::Plugin(name.clone())),
        [m, rest @ ..] if m == "--mock" || m == "demo" => {
            magic_palette::mock::parse_args(rest).map(Run::Mock)
        }
        // Chrome starts native hosts with the extension origin (and on Windows a window handle).
        [origin, ..] if origin.starts_with("chrome-extension://") => {
            Ok(Run::NativeHost(origin.clone()))
        }
        _ => Err(format!("unknown arguments: {}", args.join(" "))),
    }
}

fn exit(code: i32) -> ExitCode {
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse(&args) {
        Ok(Run::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Run::Daemon { debug }) => {
            match magic_palette::daemon::run(magic_palette::daemon::Options { debug }) {
                Ok(code) => ExitCode::from(code as u8),
                Err(e) => {
                    eprintln!("magic-palette: {e:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Ok(Run::Plugin(name)) => match name.as_str() {
            "kaihuman" => exit(palette_kaihuman::plugin::run()),
            _ => {
                eprintln!("magic-palette: no bundled plugin named {name:?} (bundled: kaihuman)");
                ExitCode::from(2)
            }
        },
        Ok(Run::Query {
            mode,
            json,
            plugins,
            text,
        }) => exit(magic_palette::query::run(
            mode.as_deref(),
            json,
            plugins,
            &text,
        )),
        Ok(Run::Mock(o)) => exit(magic_palette::mock::run(o)),
        Ok(Run::Annotate(a)) => exit(magic_palette::annotate::run(&a)),
        Ok(Run::SharePick(a)) => exit(magic_palette::share_pick::run(&a)),
        Ok(Run::Edit(a)) => exit(magic_palette::textedit::run(&a)),
        Ok(Run::NativeHost(origin)) => exit(palette_kaihuman::native_host::run(&origin)),
        Err(e) => {
            eprintln!("magic-palette: {e}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &[&str]) -> Result<Run, String> {
        parse(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn argv() {
        assert_eq!(p(&["daemon"]), Ok(Run::Daemon { debug: false }));
        assert_eq!(p(&["daemon", "--debug"]), Ok(Run::Daemon { debug: true }));
        assert_eq!(
            p(&["annotate", "--in", "a"]),
            Ok(Run::Annotate(vec!["--in".into(), "a".into()]))
        );
        assert_eq!(p(&["edit", "a"]), Ok(Run::Edit(vec!["a".into()])));
        assert_eq!(
            p(&["share-pick", "--allow-token"]),
            Ok(Run::SharePick(vec!["--allow-token".into()]))
        );
        assert_eq!(
            p(&["--plugin", "kaihuman"]),
            Ok(Run::Plugin("kaihuman".into()))
        );
        assert!(matches!(
            p(&["chrome-extension://abc/", "0"]),
            Ok(Run::NativeHost(_))
        ));
        assert_eq!(
            p(&["query", "--mode", "k", "--json", "5", "km"]),
            Ok(Run::Query {
                mode: Some("k".into()),
                json: true,
                plugins: magic_palette::query::Plugins::Off,
                text: "5 km".into()
            })
        );
        assert_eq!(
            p(&["query", "--", "--json"]),
            Ok(Run::Query {
                mode: None,
                json: false,
                plugins: magic_palette::query::Plugins::Off,
                text: "--json".into()
            })
        );
        assert!(p(&["query", "--mode"]).is_err());
        assert!(
            matches!(p(&["--mock", "--theme", "warm"]), Ok(Run::Mock(o)) if o.theme.as_deref() == Some("warm"))
        );
        assert!(p(&["--mock", "--bogus"]).is_err());
        assert!(p(&[]).is_err());
        assert!(p(&["daemon", "-x"]).is_err());
        assert!(p(&["frobnicate"]).is_err());
    }
}
