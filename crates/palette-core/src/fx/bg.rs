//! `run_background`: run to the end from `$HOME`, report `{code, last_stderr}`, optional
//! notification (`✓ cmd` / `✗ cmd — exit N: last stderr line`).

use std::process::{Command, Stdio};

use super::{FxResult, command_string, home, notify::notify};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// `None` = killed by a signal or not started.
    pub code: Option<i32>,
    pub last_stderr: String,
    /// The notification text.
    pub text: String,
}

/// Notification text for how a command ended.
pub fn describe(first_line: &str, code: Option<i32>, ok: bool, stderr: &str) -> String {
    if ok {
        return format!("✓ {first_line}");
    }
    let code = code.map_or("a signal".to_string(), |c| format!("exit {c}"));
    match stderr.lines().rev().find(|l| !l.trim().is_empty()) {
        Some(r) => format!("✗ {first_line} — {code}: {}", r.trim()),
        None => format!("✗ {first_line} — {code}"),
    }
}

pub fn run_background(argv: &[String], notify_end: bool) -> FxResult<Outcome> {
    let text_cmd = command_string(argv);
    if text_cmd.trim().is_empty() {
        return Err("there is no command to run".into());
    }
    let first = text_cmd.lines().next().unwrap_or_default().to_string();
    let out = Command::new("bash")
        .args(["-c", &text_cmd])
        .current_dir(home())
        .stdin(Stdio::null())
        .output();
    let outcome = match out {
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            Outcome {
                code: o.status.code(),
                last_stderr: err
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                text: describe(&first, o.status.code(), o.status.success(), &err),
            }
        }
        Err(e) => Outcome {
            code: None,
            last_stderr: e.to_string(),
            text: format!("✗ {first} — could not start bash: {e}"),
        },
    };
    if notify_end {
        notify("magic palette", &outcome.text);
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(c: &str) -> Outcome {
        run_background(&[c.to_string()], false).unwrap()
    }

    #[test]
    fn describes_how_a_command_ended() {
        assert_eq!(run("true").text, "✓ true");
        assert_eq!(run("exit 3").text, "✗ exit 3 — exit 3");
        let o = run("echo first >&2; echo oops >&2; exit 1");
        assert_eq!(
            o.text,
            "✗ echo first >&2; echo oops >&2; exit 1 — exit 1: oops"
        );
        assert_eq!((o.code, o.last_stderr.as_str()), (Some(1), "oops"));
        assert_eq!(run("true\nfalse").text, "✗ true — exit 1");
        assert_eq!(run("kill -9 $$").text, "✗ kill -9 $$ — a signal");
    }

    #[test]
    fn runs_from_the_home_directory() {
        let check = format!("test \"$PWD\" = '{}'", home().display());
        assert!(run(&check).text.starts_with('✓'));
    }

    #[test]
    fn argv_form_and_empty() {
        let o = run_background(&["echo".into(), "a b".into()], false).unwrap();
        assert_eq!(o.text, "✓ echo 'a b'");
        assert!(run_background(&["  ".into()], false).is_err());
        assert!(run_background(&[], false).is_err());
    }
}
