//! Effect executors: pure argv builders plus a thin spawn each (plan section 3, effects table).
//!
//! Owner: T1.9 (docs/plans/palette-3-plan.md). Module list frozen after M0.

use std::path::PathBuf;
use std::process::{Command, Stdio};

pub mod bg;
pub mod clip;
pub mod notify;
pub mod open;
pub mod save;
pub mod secret;
pub mod term;
pub mod type_text;

/// Short error text for a toast or `effect_result.error`.
pub type FxResult<T> = Result<T, String>;

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// POSIX shell quoting: `'…'` with `'` as `'\''`; plain words stay bare.
pub fn shell_quote(s: &str) -> String {
    let plain = !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./:=@%+,".contains(&b));
    if plain {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// One command string for an argv: a single element is taken as shell text (a `.commands.md`
/// command), several are quoted and joined.
pub fn command_string(argv: &[String]) -> String {
    match argv {
        [one] => one.clone(),
        _ => argv
            .iter()
            .map(|a| shell_quote(a))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// Start `argv` with no stdio and reap it in the background, so the palette can hide at once.
pub fn spawn_detached(argv: &[String], cwd: Option<&std::path::Path>) -> FxResult<()> {
    let (prog, args) = argv.split_first().ok_or("there is no command to run")?;
    let mut c = Command::new(prog);
    c.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    let mut child = c
        .spawn()
        .map_err(|e| format!("could not start {prog} ({e}); is it installed?"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_table() {
        assert_eq!(shell_quote("abc-1.2/x"), "abc-1.2/x");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(command_string(&["echo hi; ls".into()]), "echo hi; ls");
        assert_eq!(command_string(&["echo".into(), "a b".into()]), "echo 'a b'");
    }
}
