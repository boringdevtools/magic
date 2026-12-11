//! msh: small interactive shell for the magic toolbox. T0 skeleton: argv is complete, bodies are stubs.
#![allow(dead_code)] // stubs until their task lands; T10 removes this

mod ast;
mod atuin;
mod builtins;
mod complete;
mod config;
mod editor;
mod envsrc;
mod exec;
mod expand;
mod fallback;
mod glob;
mod history;
mod jobs;
mod lex;
mod parse;
mod prompt;
mod stats;
mod term;

use std::process::ExitCode;

const USAGE: &str = "usage: msh [-c <line> [name args...]] | --check | --stats | --version | -h";

#[derive(Debug, PartialEq)]
pub enum Mode {
    Interactive,
    Command { line: String, args: Vec<String> },
    Check,
    Stats,
    Version,
    Help,
}

/// Parse argv (without the program name).
pub fn parse_args(args: &[String]) -> Result<Mode, String> {
    let mut it = args.iter();
    let Some(first) = it.next() else {
        return Ok(Mode::Interactive);
    };
    let rest: Vec<String> = it.cloned().collect();
    match first.as_str() {
        "-c" => match rest.split_first() {
            Some((line, args)) => Ok(Mode::Command {
                line: line.clone(),
                args: args.to_vec(),
            }),
            None => Err("-c needs an argument".into()),
        },
        "--check" | "--stats" | "--version" | "-h" if !rest.is_empty() => {
            Err(format!("unexpected argument: {}", rest[0]))
        }
        "--check" => Ok(Mode::Check),
        "--stats" => Ok(Mode::Stats),
        "--version" => Ok(Mode::Version),
        "-h" => Ok(Mode::Help),
        other => Err(format!("unknown argument: {other}")),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_args(&args) {
        Ok(Mode::Version) => {
            println!("msh {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Ok(Mode::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Mode::Interactive | Mode::Command { .. } | Mode::Check | Mode::Stats) => {
            unimplemented!("msh: mode not implemented yet")
        }
        Err(msg) => {
            eprintln!("msh: {msg}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Mode, String> {
        parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn argv_table() {
        assert_eq!(p(&[]), Ok(Mode::Interactive));
        assert_eq!(
            p(&["-c", "x"]),
            Ok(Mode::Command {
                line: "x".into(),
                args: vec![]
            })
        );
        assert_eq!(
            p(&["-c", "x", "n", "a"]),
            Ok(Mode::Command {
                line: "x".into(),
                args: vec!["n".into(), "a".into()]
            })
        );
        assert_eq!(p(&["--check"]), Ok(Mode::Check));
        assert_eq!(p(&["--stats"]), Ok(Mode::Stats));
        assert_eq!(p(&["--version"]), Ok(Mode::Version));
        assert_eq!(p(&["-h"]), Ok(Mode::Help));
        assert!(p(&["-c"]).is_err());
        assert!(p(&["--nope"]).is_err());
        assert!(p(&["--check", "x"]).is_err());
    }
}
