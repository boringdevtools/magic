//! `magic-palette`: `daemon` | `--plugin <name>` | `chrome-extension://…` (native host).
//! Owner: T1.7 (argv dispatch bodies), T4.9 (native host).

use std::process::ExitCode;

const USAGE: &str =
    "usage: magic-palette daemon [--debug] | --plugin <name> | chrome-extension://<id>/
Normally started by `magic palette toggle`.";

/// What argv asks for.
#[derive(Debug, PartialEq, Eq)]
enum Run {
    Daemon { debug: bool },
    Plugin(String),
    NativeHost(String),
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
        [p, name] if p == "--plugin" => Ok(Run::Plugin(name.clone())),
        // Chrome starts native hosts with the extension origin (and on Windows a window handle).
        [origin, ..] if origin.starts_with("chrome-extension://") => {
            Ok(Run::NativeHost(origin.clone()))
        }
        _ => Err(format!("unknown arguments: {}", args.join(" "))),
    }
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
        Ok(run) => {
            eprintln!("magic-palette: {run:?} is not implemented yet");
            ExitCode::FAILURE
        }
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
            p(&["--plugin", "kaihuman"]),
            Ok(Run::Plugin("kaihuman".into()))
        );
        assert!(matches!(
            p(&["chrome-extension://abc/", "0"]),
            Ok(Run::NativeHost(_))
        ));
        assert!(p(&[]).is_err());
        assert!(p(&["daemon", "-x"]).is_err());
        assert!(p(&["frobnicate"]).is_err());
    }
}
