//! `magic edit`: the text editor. The window is `magic-palette edit`, one process per file; this
//! starts it (detached, or waited for as `$EDITOR`) and makes it the program for text files.

use anyhow::{Context, Result, bail};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::palette::client;

const USAGE: &str = "\
usage: magic edit [--wait] [--line N] [FILE[:LINE]]...
       magic edit --default

Opens each file in a window of its own; without a file, an empty one. Ctrl+K lists the commands.

  --wait      stay until the windows are closed: EDITOR=\"magic edit --wait\"
  --line N    go to line N of the next file (+N works too)
  --default   open text files from other programs here (xdg-open, file managers)";

const DESKTOP_ID: &str = "magic-edit.desktop";
/// Opened here after `--default`.
const TYPES: &[&str] = &[
    "text/plain",
    "text/markdown",
    "text/css",
    "text/javascript",
    "application/javascript",
    "application/json",
    "application/toml",
    "application/yaml",
    "application/x-yaml",
    "application/xml",
    "application/x-shellscript",
    "text/rust",
    "text/x-log",
    "text/x-python",
    // What shared-mime-info makes of .ts files.
    "text/vnd.trolltech.linguist",
];
/// Offered in "Open with", but a browser or a spreadsheet stays the default.
const OFFERED: &[&str] = &["text/html", "text/csv"];
/// How long a detached window has to fail before it counts as started.
const EARLY: Duration = Duration::from_millis(300);

#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    wait: bool,
    default: bool,
    help: bool,
    /// argv after `magic-palette edit`, one per window.
    windows: Vec<Vec<String>>,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut out = Args::default();
    let (mut line, mut plain) = (None::<String>, false);
    let mut it = args.iter();
    let number = |n: &str| match n.parse::<usize>() {
        Ok(_) => Ok(Some(n.to_string())),
        Err(_) => Err(format!("not a line number: {n}")),
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" if !plain => plain = true,
            "--wait" | "-w" if !plain => out.wait = true,
            "--default" if !plain => out.default = true,
            "--help" | "-h" if !plain => out.help = true,
            "--line" if !plain => line = number(it.next().ok_or("--line needs a number")?)?,
            a if a.starts_with('+') && !plain => line = number(&a[1..])?,
            a if a.starts_with('-') && !plain => return Err(format!("unexpected: {a}")),
            a => {
                let mut w = Vec::new();
                if let Some(n) = line.take() {
                    w.extend(["--line".to_string(), n]);
                }
                w.extend(["--".to_string(), a.to_string()]);
                out.windows.push(w);
            }
        }
    }
    if line.is_some() {
        return Err("a line number goes before its file".into());
    }
    if out.default && (out.wait || !out.windows.is_empty()) {
        return Err("--default stands alone".into());
    }
    if out.windows.is_empty() {
        out.windows.push(Vec::new());
    }
    Ok(out)
}

pub fn run(args: Vec<String>) -> Result<()> {
    let args = match parse(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("edit: {e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    if args.help {
        println!("{USAGE}");
        return Ok(());
    }
    let Some(bin) = client::locate() else {
        bail!(
            "edit needs magic-palette (beside magic or on PATH); install it with:\n  {}",
            client::INSTALL_LINE
        );
    };
    if args.default {
        return make_default();
    }
    let code = if args.wait {
        wait(&bin, &args.windows)?
    } else {
        detach(&bin, &args.windows)?
    };
    match code {
        0 => Ok(()),
        c => std::process::exit(c),
    }
}

fn window(bin: &Path, args: &[String]) -> Command {
    let mut c = Command::new(bin);
    c.arg("edit").args(args);
    c
}

/// The worst exit code once every window is closed.
fn wait(bin: &Path, windows: &[Vec<String>]) -> Result<i32> {
    let open = |w: &Vec<String>| {
        let started = window(bin, w).stdin(Stdio::null()).spawn();
        started.with_context(|| format!("run {}", bin.display()))
    };
    let children = windows.iter().map(open).collect::<Result<Vec<Child>>>()?;
    let mut worst = 0;
    for mut c in children {
        worst = worst.max(c.wait()?.code().unwrap_or(1));
    }
    Ok(worst)
}

/// Starts the windows on their own and reports those that fail at once (no desktop, say).
fn detach(bin: &Path, windows: &[Vec<String>]) -> Result<i32> {
    use std::os::unix::process::CommandExt;
    let mut started = Vec::new();
    for w in windows {
        // A file, not a pipe: the window outlives this process and may still write to it.
        let log = tempfile::tempfile()?;
        let child = window(bin, w)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log.try_clone()?)
            .process_group(0)
            .spawn()
            .with_context(|| format!("run {}", bin.display()))?;
        started.push((child, log));
    }
    let until = Instant::now() + EARLY;
    let mut worst = 0;
    while Instant::now() < until && !started.is_empty() {
        std::thread::sleep(Duration::from_millis(10));
        let mut open = Vec::new();
        for (mut child, mut log) in started {
            let Some(status) = child.try_wait()? else {
                open.push((child, log));
                continue;
            };
            let mut text = String::new();
            log.rewind()?;
            log.read_to_string(&mut text)?;
            eprint!("{text}");
            worst = worst.max(status.code().unwrap_or(1));
        }
        started = open;
    }
    Ok(worst)
}

fn data_home() -> PathBuf {
    match std::env::var("XDG_DATA_HOME") {
        Ok(d) if !d.is_empty() => d.into(),
        _ => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"),
    }
}

/// `path` as one quoted argument of a desktop entry's `Exec`.
fn exec_quote(path: &str) -> String {
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            // Once for the quotes, once for the string value.
            '"' | '`' | '$' => out.extend(['\\', '\\', c]),
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out + "\""
}

fn desktop_entry(exe: &str) -> String {
    let types = [TYPES, OFFERED].concat().join(";");
    format!(
        "[Desktop Entry]\nType=Application\nName=Magic Edit\nGenericName=Text Editor\n\
Comment=Edit text files\nExec={} edit %F\nIcon=accessories-text-editor\nTerminal=false\n\
Categories=Utility;TextEditor;\nKeywords=text;editor;notes;\nStartupWMClass=magic-edit\n\
MimeType={types};\n",
        exec_quote(exe)
    )
}

fn make_default() -> Result<()> {
    let dir = data_home().join("applications");
    let exe = std::env::current_exe()?;
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(DESKTOP_ID);
    std::fs::write(&file, desktop_entry(&exe.to_string_lossy()))
        .with_context(|| format!("write {}", file.display()))?;
    // Only speeds up "Open with"; the default works without it.
    let _ = Command::new("update-desktop-database")
        .arg(&dir)
        .stderr(Stdio::null())
        .status();
    let before = Command::new("xdg-mime")
        .args(["query", "default", TYPES[0]])
        .output()
        .context("run xdg-mime (package xdg-utils)")?;
    let before = String::from_utf8_lossy(&before.stdout).trim().to_string();
    let ok = Command::new("xdg-mime")
        .args(["default", DESKTOP_ID])
        .args(TYPES)
        .status()?;
    if !ok.success() {
        bail!("xdg-mime default failed");
    }
    println!("text files now open in magic edit");
    if !before.is_empty() && before != DESKTOP_ID {
        println!(
            "back to the old one: xdg-mime default {before} {}",
            TYPES.join(" ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Args, String> {
        parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn one_window_per_file_with_its_line() {
        let a = p(&["-w", "a:3", "--line", "7", "b", "+9", "c", "--", "-d"]).unwrap();
        assert!(a.wait);
        assert_eq!(
            a.windows,
            [
                vec!["--", "a:3"],
                vec!["--line", "7", "--", "b"],
                vec!["--line", "9", "--", "c"],
                vec!["--", "-d"]
            ]
        );
        assert_eq!(p(&[]).unwrap().windows, [Vec::<String>::new()]);
        for bad in [
            &["--nope"][..],
            &["--line"],
            &["--line", "x", "a"],
            &["a", "+3"],
            &["--default", "a"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn exec_line_survives_odd_paths() {
        assert_eq!(exec_quote("/opt/my bin/magic"), "\"/opt/my bin/magic\"");
        assert_eq!(exec_quote("/a$b%c"), "\"/a\\\\$b%%c\"");
    }
}
