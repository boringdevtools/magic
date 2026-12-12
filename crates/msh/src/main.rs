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

use editor::Read;
use exec::Shell;
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::sync::atomic::Ordering;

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
        Ok(Mode::Command { line, args }) => {
            let mut args = args;
            if args.is_empty() {
                args.push("msh".into());
            }
            let mut sh = Shell::new(false, args);
            configure(&mut sh);
            let st = sh.run_text(&line);
            ExitCode::from(sh.exit.unwrap_or(st) as u8)
        }
        Ok(Mode::Interactive) => {
            let tty = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
            let mut sh = Shell::new(tty, vec!["msh".into()]);
            let cfg = configure(&mut sh);
            let exit_at_prompt = std::env::var_os("MSH_EXIT_AT_PROMPT").is_some_and(|v| v == "1");
            let st = if tty {
                let hist = history::History::spawn_load(
                    history_path(&sh.vars),
                    cfg.map_or(10000, |c| c.history.size),
                );
                let mut ed = editor::Editor::default();
                ed.exit_at_prompt = exit_at_prompt;
                repl(&mut sh, &mut ed, &hist, true)
            } else {
                repl(
                    &mut sh,
                    &mut CookedReader::default(),
                    &history::History::new(vec![]),
                    false,
                )
            };
            ExitCode::from(st as u8)
        }
        Ok(Mode::Check) => check(),
        Ok(Mode::Stats) => unimplemented!("msh: --stats is T9"),
        Err(msg) => {
            eprintln!("msh: {msg}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// `$XDG_STATE_HOME/magic/msh/history`, else `~/.local/state/magic/msh/history`.
fn history_path(env: &std::collections::BTreeMap<String, String>) -> std::path::PathBuf {
    let base = match env.get("XDG_STATE_HOME").filter(|p| !p.is_empty()) {
        Some(x) => std::path::PathBuf::from(x),
        None => std::path::PathBuf::from(env.get("HOME").cloned().unwrap_or_default())
            .join(".local/state"),
    };
    base.join("magic/msh/history")
}

/// Config → shell state: `[env]`, `path`, aliases, fns, fallback. D6: errors only warn.
fn configure(sh: &mut Shell) -> Option<config::Config> {
    let path = config::config_path(&sh.vars);
    let cfg = match config::Config::load(&path) {
        Ok((cfg, warnings)) => {
            for w in warnings {
                eprintln!("msh: config: {}: warning: {w}", path.display());
            }
            cfg
        }
        Err(e) => {
            eprintln!("msh: config: {e}");
            return None;
        }
    };
    match config::apply_env(&cfg, &sh.vars) {
        Ok(kv) => sh.vars.extend(kv),
        Err(e) => eprintln!("msh: config: {}: {e}", path.display()),
    }
    sh.aliases = cfg.alias.clone();
    sh.fns = cfg.fns.clone();
    sh.fallback = cfg.fallback.clone();
    Some(cfg)
}

/// `msh --check`: load the config, parse every alias and native fn body; 0 or 1.
fn check() -> ExitCode {
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    let path = config::config_path(&env);
    let (cfg, warnings) = match config::Config::load(&path) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("msh: config: {e}");
            return ExitCode::FAILURE;
        }
    };
    for w in warnings {
        eprintln!("msh: config: {}: warning: {w}", path.display());
    }
    let mut ok = config::apply_env(&cfg, &env)
        .map_err(|e| eprintln!("msh: config: {e}"))
        .is_ok();
    let bodies = cfg.alias.iter().map(|(k, v)| ("alias", k, v));
    let fns = cfg.fns.iter().filter_map(|(k, f)| match f {
        config::FnDef::Native(v) => Some(("fn", k, v)),
        config::FnDef::Sh { .. } => None,
    });
    for (kind, name, body) in bodies.chain(fns) {
        if let Err(e) = parse::parse_line(body) {
            eprintln!(
                "msh: config: {kind} {name}: parse error at {}: {}",
                e.pos + 1,
                e.msg
            );
            ok = false;
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Cooked-mode line reader (stdin, no editor); used until T6 and when stdin is not a tty (C3).
/// Reads fd 0 one byte at a time (no read-ahead), so a script's later lines stay on stdin for the
/// commands it runs (`printf 'head -1\nfoo\n' | msh` gives `foo` to head, as in sh).
pub struct CookedReader {
    stdin: Option<std::fs::File>,
}

impl Default for CookedReader {
    fn default() -> CookedReader {
        use std::os::fd::AsFd;
        let fd = std::io::stdin().as_fd().try_clone_to_owned().ok();
        CookedReader {
            stdin: fd.map(std::fs::File::from),
        }
    }
}

impl CookedReader {
    /// Print `prompt` on stderr (when not empty) and read one line.
    pub fn read(&mut self, prompt: &str) -> std::io::Result<Read> {
        if !prompt.is_empty() {
            eprint!("{prompt}");
            std::io::stderr().flush()?;
        }
        use std::io::Read as _;
        let Some(f) = self.stdin.as_mut() else {
            return Ok(Read::Eof);
        };
        let (mut line, mut b) = (Vec::new(), [0u8]);
        loop {
            match f.read(&mut b) {
                Ok(0) if line.is_empty() => return Ok(Read::Eof),
                Ok(0) => break,
                Ok(_) => {
                    line.push(b[0]);
                    if b[0] == b'\n' {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) if e.raw_os_error() == Some(5) => return Ok(Read::Eof), // EIO: tty gone
                Err(e) => return Err(e),
            }
        }
        Ok(Read::Line(String::from_utf8_lossy(&line).into_owned()))
    }
}

impl editor::LineReader for CookedReader {
    fn read_line(&mut self, cx: &mut editor::ReadCx<'_>) -> std::io::Result<Read> {
        let p = (cx.prompt)(0);
        self.read(&p.lines.join("\n"))
    }
}

/// Read-eval loop. Lines are joined while `parse::incomplete` (D7; the editor joins them itself).
/// Returns the exit status.
fn repl(
    sh: &mut Shell,
    rd: &mut dyn editor::LineReader,
    hist: &history::History,
    tty: bool,
) -> i32 {
    let exit_at_prompt = std::env::var_os("MSH_EXIT_AT_PROMPT").is_some_and(|v| v == "1");
    let (_tx, rx) = std::sync::mpsc::channel();
    let mut generation = 0;
    let mut completer = complete::Completer::new(config::CompleteCfg::default());
    let dirs: Vec<std::path::PathBuf> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    completer.path_cmds = std::sync::Arc::new(complete::sources::scan_path(&dirs));
    let mut buf = String::new();
    loop {
        if sh.jobs.hup.load(Ordering::Relaxed) {
            break;
        }
        if buf.is_empty() {
            sh.jobs.reap();
        }
        let p = match (tty, buf.is_empty()) {
            (false, _) => "",
            (true, true) => "msh❯ ",
            (true, false) => "> ",
        };
        let prompt = |_w: u16| prompt::PromptText {
            lines: vec![p.to_string()],
            width_last: editor::render::visible_width(p),
        };
        generation += 1;
        let r = rd.read_line(&mut editor::ReadCx {
            prompt: &prompt,
            history: hist,
            complete: &mut completer,
            rx: &rx,
            generation,
        });
        if exit_at_prompt && tty {
            return 0;
        }
        match r {
            Ok(Read::Line(l)) => buf.push_str(&l),
            Ok(Read::Interrupted) => {
                buf.clear();
                continue;
            }
            Ok(Read::Eof) | Err(_) => {
                if !buf.is_empty() {
                    let text = std::mem::take(&mut buf);
                    sh.run_text(&text);
                    if sh.exit.is_some() {
                        break;
                    }
                }
                if !tty || sh.jobs.may_exit() {
                    break;
                }
                continue;
            }
        }
        if parse::incomplete(&buf) {
            continue;
        }
        let text = std::mem::take(&mut buf);
        if text.split_whitespace().next() != Some("exit") {
            sh.jobs.warned = false; // D10: warn again after any other command
        }
        let text = text.trim_end_matches('\n');
        hist.add(text);
        sh.run_text(text);
        if sh.exit.is_some() {
            break;
        }
    }
    sh.jobs.hangup_all();
    sh.exit.unwrap_or(sh.status)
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
