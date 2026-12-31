//! The commands of magic and cospace that an agent can run: they end by themselves, open no picker, and neither give out
//! secrets nor listen to the user.

use std::io::{Read, Seek};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

const LIMIT: Duration = Duration::from_secs(60);
const MOST: usize = 16 * 1024;

struct Allowed {
    /// How it begins.
    words: &'static str,
    /// What may follow, for people and agents.
    args: &'static str,
    /// Without so many it would ask on the terminal.
    least: usize,
    flags: &'static [&'static str],
    /// Goes at the end by itself.
    always: &'static [&'static str],
    does: &'static str,
}

const fn one(words: &'static str, args: &'static str, least: usize, does: &'static str) -> Allowed {
    Allowed {
        words,
        args,
        least,
        flags: &[],
        always: &[],
        does,
    }
}

const ALLOWED: &[Allowed] = &[
    one("cospace theme", "", 0, "the themes, and which is in use"),
    one("cospace theme set", "NAME", 1, "use this theme everywhere"),
    one("cospace theme next", "", 0, "the next theme"),
    one("cospace wallpaper", "", 0, "the wallpapers there are"),
    one("cospace wallpaper set", "FILE", 1, "use this picture"),
    one("cospace wallpaper next", "", 0, "the next picture"),
    one("cospace night", "[on|off|auto]", 0, "warmer colors"),
    one(
        "cospace light",
        "+10|-10|40|max",
        1,
        "brightness of the screens",
    ),
    one("cospace quiet", "[on|off]", 0, "let notifications wait"),
    one(
        "cospace awake",
        "[30m|2h|work|on|off]",
        0,
        "keep the screen on",
    ),
    one("cospace mic", "", 0, "whether the microphones are on"),
    one(
        "cospace mic mute",
        "",
        0,
        "all microphones off; only the user turns them on",
    ),
    one(
        "cospace remind add",
        "WHEN WORDS",
        2,
        "a reminder: `25m tea`, `14:30 call mom`",
    ),
    one("cospace remind list", "", 0, "reminders to come"),
    one("cospace remind cancel", "ID", 1, "forget a reminder"),
    one(
        "cospace layout",
        "",
        0,
        "the layouts of a workspace, and mistakes in them; use one with `act`",
    ),
    one(
        "cospace preset",
        "",
        0,
        "the presets, and mistakes in them; open one with `act`",
    ),
    one(
        "cospace profile list",
        "",
        0,
        "the profiles, and mistakes in them",
    ),
    one(
        "cospace task list",
        "",
        0,
        "pieces of work with their workspace, branch and directory",
    ),
    one(
        "cospace meeting list",
        "",
        0,
        "the meetings of today and tomorrow",
    ),
    one("cospace downloads list", "", 0, "the latest downloads"),
    one("cospace keys", "", 0, "all shortcuts"),
    one("cospace doctor", "", 0, "what the desktop lacks"),
    one("magic monitors status", "", 0, "the monitors"),
    one(
        "magic monitors extend",
        "[left|right|above|below]",
        0,
        "all on, side by side",
    ),
    one("magic monitors laptop", "", 0, "only the laptop screen"),
    one(
        "magic monitors external",
        "",
        0,
        "all but the laptop screen",
    ),
    one("magic monitors mirror", "", 0, "the same on all"),
    one(
        "magic monitors use",
        "MONITOR...",
        1,
        "exactly these, from left to right",
    ),
    one(
        "magic monitors align",
        "EDGE [PIXELS]",
        1,
        "line them up: center, top, bottom",
    ),
    one("magic monitors on", "MONITOR", 1, "turn one on"),
    one("magic monitors off", "MONITOR", 1, "turn one off"),
    one("magic monitors scale", "MONITOR 1.5", 2, "set the scale"),
    one(
        "magic monitors mode",
        "MONITOR [2560x1440@144]",
        1,
        "set the mode, or list them",
    ),
    one(
        "magic monitors auto",
        "",
        0,
        "the remembered arrangement again",
    ),
    one("magic audio status", "", 0, "speakers and microphones"),
    one(
        "magic audio out",
        "DEVICE",
        1,
        "hear sound there; a part of the name is enough",
    ),
    one("magic audio in", "DEVICE", 1, "speak into this one"),
    one("magic audio vol", "40|+5|-5", 1, "the volume"),
    one("magic audio mute", "", 0, "sound off or on"),
    one("magic power status", "", 0, "the power profile"),
    one(
        "magic power",
        "power-saver|balanced|performance",
        1,
        "use this power profile",
    ),
    one("magic palette theme list", "", 0, "themes of the palette"),
    one(
        "magic palette theme set",
        "NAME",
        1,
        "use this theme in the palette",
    ),
    one("magic palette plugin list", "", 0, "plugins of the palette"),
    one(
        "magic palette plugin enable",
        "NAME",
        1,
        "turn an installed plugin on",
    ),
    one(
        "magic palette plugin disable",
        "NAME",
        1,
        "turn a plugin off",
    ),
    one("magic app list", "", 0, "web apps"),
    one(
        "magic app open",
        "NAME",
        1,
        "go to the app's window, or start it",
    ),
    Allowed {
        words: "magic shot screen",
        args: "[--all]",
        least: 0,
        flags: &["--all"],
        always: &["--no-edit", "--save"],
        does: "a picture of the screen as a file, to check your work",
    },
    Allowed {
        words: "magic shot window",
        args: "",
        least: 0,
        flags: &[],
        always: &["--no-edit", "--save"],
        does: "a picture of the focused window as a file",
    },
    Allowed {
        words: "magic apps",
        args: "[--sort cpu|mem|io]",
        least: 0,
        flags: &["--sort"],
        always: &["--once"],
        does: "CPU and memory per app",
    },
    Allowed {
        words: "magic repo",
        args: "",
        least: 0,
        flags: &[],
        always: &["--json"],
        does: "the user's repositories",
    },
    one(
        "magic config status",
        "",
        0,
        "the repository that keeps the settings",
    ),
    one(
        "magic config sync",
        "",
        0,
        "send and fetch the settings now",
    ),
    one(
        "magic config check",
        "[DIR]",
        0,
        "whether the files in a checkout of that repository would work",
    ),
    one("magic sync status", "", 0, "one-way folder syncs"),
    one("magic drive status", "[NAME]", 0, "two-way folder syncs"),
    one("magic backup list", "", 0, "the backups there are"),
    Allowed {
        always: &["--json"],
        ..one(
            "magic search list",
            "[WORDS]",
            0,
            "what the user searched the web for before, with the answers",
        )
    },
    Allowed {
        always: &["--text"],
        ..one(
            "magic search show",
            "NAME",
            1,
            "one search with its answer and sources",
        )
    },
    Allowed {
        always: &["--no-answer"],
        ..one(
            "magic search ask",
            "QUESTION",
            1,
            "several search engines at once: the pages, with their texts in files",
        )
    },
    one(
        "magic search more",
        "NAME WORDS|ADDRESS",
        2,
        "search again for it, or read one page",
    ),
    one(
        "magic search check",
        "NAME",
        1,
        "whether the quotes of an answer are on their pages",
    ),
    one(
        "magic record status",
        "",
        0,
        "whether the screen is recorded",
    ),
    one("magic transcribe status", "", 0, "whether dictation runs"),
    one(
        "magic doctor",
        "",
        0,
        "what magic lacks, and how to install it",
    ),
];

pub fn list() -> Json {
    let line =
        |a: &Allowed| format!("{} {}", a.words, a.args).trim_end().to_owned() + ": " + a.does;
    ALLOWED.iter().map(line).collect()
}

/// The most words that fit, and what comes after them.
fn allowed(command: &[String]) -> Result<(&'static Allowed, &[String]), String> {
    let begins = |a: &&Allowed| {
        let words: Vec<&str> = a.words.split(' ').collect();
        command.len() >= words.len() && words.iter().zip(command).all(|(a, b)| a == b)
    };
    let found = ALLOWED.iter().filter(begins).max_by_key(|a| a.words.len());
    let no = || {
        format!(
            "`{}` cannot be run here. `run` without a command lists what can; with a shell of your own you may use that",
            command.join(" ")
        )
    };
    let found = found.ok_or_else(no)?;
    let rest = &command[found.words.split(' ').count()..];
    if found.args.is_empty() && !rest.is_empty() {
        return Err(no());
    }
    let number = |w: &str| w[1..].starts_with(|c: char| c.is_ascii_digit());
    if let Some(flag) = rest
        .iter()
        .find(|w| w.starts_with('-') && !number(w) && !found.flags.contains(&w.as_str()))
    {
        return Err(format!("`{}` takes no {flag} here", found.words));
    }
    if rest.len() < found.least {
        return Err(format!("it needs more: {} {}", found.words, found.args));
    }
    Ok((found, rest))
}

pub fn run(cospace: Option<&Path>, command: &[String]) -> Result<Json, String> {
    if command.is_empty() {
        return Ok(json!({ "commands": list() }));
    }
    let (found, rest) = allowed(command)?;
    let mut words = found.words.split(' ');
    let program = match words.next() {
        Some("cospace") => cospace.ok_or("cospace is not installed here")?.to_owned(),
        _ => std::env::current_exe().map_err(|e| e.to_string())?,
    };
    let mut child = Command::new(program);
    child.args(words).args(rest).args(found.always);
    let (status, out, err) = finish(&mut child, LIMIT)?;
    let mut answer = json!({ "exit": status.code(), "output": out.trim_end() });
    if !err.trim().is_empty() {
        answer["messages"] = err.trim_end().into();
    }
    if status.success() {
        Ok(answer)
    } else {
        Err(answer.to_string())
    }
}

/// Into files: a program that the command starts may keep its output open for as long as it runs.
fn finish(command: &mut Command, limit: Duration) -> Result<(ExitStatus, String, String), String> {
    let file = || tempfile::tempfile().map_err(|e| e.to_string());
    let clone = |f: &std::fs::File| f.try_clone().map_err(|e| e.to_string());
    let (out, err) = (file()?, file()?);
    let mut child = command
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(clone(&out)?)
        .stderr(clone(&err)?)
        .spawn()
        .map_err(|e| format!("cannot run it: {e}"))?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "stopped: it was not done after {} seconds",
                limit.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Ok((status, read(out)?, read(err)?))
}

fn read(mut file: std::fs::File) -> Result<String, String> {
    let mut bytes = Vec::new();
    file.rewind()
        .and_then(|()| file.take(MOST as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    let cut = bytes.len() > MOST;
    bytes.truncate(MOST);
    let text = String::from_utf8_lossy(&bytes);
    Ok(if cut {
        format!("{text}\n(cut here)")
    } else {
        text.into_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(command: &str) -> Result<(&'static str, usize), String> {
        let words: Vec<String> = command.split(' ').map(Into::into).collect();
        allowed(&words).map(|(a, rest)| (a.words, rest.len()))
    }

    #[test]
    fn only_what_is_listed_runs() {
        assert_eq!(ask("magic audio vol -5"), Ok(("magic audio vol", 1)));
        assert_eq!(ask("magic power balanced"), Ok(("magic power", 1)));
        assert_eq!(ask("magic power status"), Ok(("magic power status", 0)));
        assert_eq!(ask("magic shot screen --all"), Ok(("magic shot screen", 1)));
        for no in [
            "magic",
            "magic env ls",
            "magic slack read x",
            "magic monitors",
            "magic monitors align",
            "magic audio",
            "cospace mic unmute",
            "cospace theme set nord --config x",
            "cospace approve",
            "magic transcribe start",
            "magic shot screen --copy",
            "magic doctor x",
            "rm -rf /",
            "magic audio vol -",
            "magic audio out -h",
        ] {
            assert!(ask(no).is_err(), "{no}");
        }
    }

    #[test]
    fn a_command_ends_even_if_its_child_does_not() {
        let mut sh = Command::new("sh");
        sh.args(["-c", "echo hi; echo oh >&2; sleep 5 &"]);
        let start = Instant::now();
        let (status, out, err) = finish(&mut sh, LIMIT).unwrap();
        assert!(status.success() && out == "hi\n" && err == "oh\n");
        assert!(start.elapsed() < Duration::from_secs(3));
        let mut sh = Command::new("sleep");
        assert!(
            finish(sh.arg("9"), Duration::from_millis(50))
                .unwrap_err()
                .contains("stopped")
        );
    }
}
