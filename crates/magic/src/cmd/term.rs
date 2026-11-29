//! `magic term` / `bt`: share a tmux session in the browser through ttyd.
//!
//! Port of the `bt` bash script. State lives in `$XDG_RUNTIME_DIR/bt-sessions`
//! (fallback `/tmp`), one file per session holding its port.

use anyhow::{Context, Result, bail};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BASE_PORT: u32 = 57731;
const DEFAULT_SESSION: &str = "presentation";
const DOMAIN: &str = "terminal.localhost";

const HELP: &str = "Usage: bt [option] [name]

Each session runs under its own tmux session and its own port,
so you can run several at once. 'name' defaults to 'presentation'.

Options:
  -p, --present [name]   Start presentation mode (Two-way: write in Chrome & terminal)
  -s, --share   [name]   Start screen-share mode (Read-only Chrome; type in terminal only)
  -k, --kill    [name]   Stop one session, or all sessions if no name is given
  -l, --list             List running sessions and their URLs
  -h, --help             Show this help";

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Present(String),
    Share(String),
    Kill(Option<String>),
    List,
    Help,
}

fn parse_args(args: &[String]) -> Result<Action, String> {
    let name = || args.get(1).filter(|s| !s.is_empty()).cloned();
    let or_default = || name().unwrap_or_else(|| DEFAULT_SESSION.to_string());
    match args.first().map(String::as_str) {
        None | Some("") | Some("-h") | Some("--help") => Ok(Action::Help),
        Some("-p") | Some("--present") => Ok(Action::Present(or_default())),
        Some("-s") | Some("--share") => Ok(Action::Share(or_default())),
        Some("-k") | Some("--kill") => Ok(Action::Kill(name())),
        Some("-l") | Some("--list") => Ok(Action::List),
        Some(other) => Err(format!("Invalid option: {other}")),
    }
}

/// POSIX `cksum` of `data` (CRC-32, poly 0x04C11DB7, length appended, complemented).
fn cksum(data: &[u8]) -> u32 {
    let mut crc: u32 = 0;
    let mut feed = |b: u8| {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    };
    for &b in data {
        feed(b);
    }
    let mut len = data.len();
    while len > 0 {
        feed((len & 0xff) as u8);
        len >>= 8;
    }
    !crc
}

/// Deterministic starting port for a session name (matches bash `cksum <<< name`).
fn base_port(name: &str) -> u32 {
    let mut input = name.as_bytes().to_vec();
    input.push(b'\n');
    BASE_PORT + cksum(&input) % 1000
}

fn find_free_port(name: &str, is_free: impl Fn(u16) -> bool) -> Result<u16> {
    let mut port = base_port(name);
    while port <= u32::from(u16::MAX) {
        if is_free(port as u16) {
            return Ok(port as u16);
        }
        port += 1;
    }
    bail!("no free port found for session '{name}'")
}

fn port_is_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok() && TcpListener::bind(("0.0.0.0", port)).is_ok()
}

fn state_dir() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    base.join("bt-sessions")
}

fn read_port(file: &Path) -> Option<u16> {
    std::fs::read_to_string(file).ok()?.trim().parse().ok()
}

/// Session names become file names and tmux targets; refuse anything path-like.
fn validate_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.starts_with('.')
        || name.contains(['/', '\\', ':', '\0'])
        || name.chars().any(char::is_whitespace)
    {
        bail!("invalid session name '{name}'");
    }
    Ok(())
}

fn have(cmd: &str) -> bool {
    Command::new(cmd)
        .arg("-V")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

fn require_tools() -> Result<()> {
    for cmd in ["ttyd", "tmux"] {
        if !have(cmd) {
            bail!(
                "'{cmd}' is not installed (install it with your package manager, e.g. apt/pacman/brew)"
            );
        }
    }
    Ok(())
}

fn quiet(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn kill_session(dir: &Path, name: &str) {
    let state_file = dir.join(name);
    if let Some(port) = read_port(&state_file) {
        // Best effort: lsof is optional; without it the ttyd process may linger.
        if let Ok(out) = Command::new("lsof")
            .args(["-t", &format!("-i:{port}")])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        {
            for pid in String::from_utf8_lossy(&out.stdout).split_whitespace() {
                quiet("kill", &["-9", pid]);
            }
        }
    }
    let _ = std::fs::remove_file(&state_file);
    quiet("tmux", &["kill-session", "-t", &format!("bt-{name}")]);
}

fn session_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn kill_all(dir: &Path) {
    let names = session_names(dir);
    if names.is_empty() {
        println!("No running sessions.");
        return;
    }
    for n in &names {
        kill_session(dir, n);
    }
    println!("🔴 All presentation sessions and backends stopped.");
}

fn list_sessions(dir: &Path) {
    println!("Running sessions:");
    let mut found = false;
    for name in session_names(dir) {
        let file = dir.join(&name);
        let Some(port) = read_port(&file) else {
            continue;
        };
        if quiet("tmux", &["has-session", "-t", &format!("bt-{name}")]) {
            println!("  {name:<20} http://{DOMAIN}:{port}");
            found = true;
        } else {
            let _ = std::fs::remove_file(&file); // stale entry
        }
    }
    if !found {
        println!("  (none running)");
    }
}

fn start_backend(dir: &Path, name: &str, writable: bool) -> Result<u16> {
    validate_name(name)?;
    require_tools()?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    kill_session(dir, name);
    let port = find_free_port(name, port_is_free)?;
    std::fs::write(dir.join(name), format!("{port}\n")).context("writing state file")?;

    let target = format!("bt-{name}");
    if !quiet("tmux", &["new-session", "-d", "-s", &target]) {
        let _ = std::fs::remove_file(dir.join(name));
        bail!("failed to start tmux session '{target}'");
    }
    let mut ttyd = Command::new("ttyd");
    if writable {
        ttyd.arg("-W");
    }
    ttyd.args([
        "-p",
        &port.to_string(),
        "tmux",
        "attach-session",
        "-t",
        &target,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        ttyd.process_group(0); // survive the terminal closing
    }
    // Dropping the Child does not kill it; ttyd keeps running detached.
    ttyd.spawn().context("failed to start ttyd")?;
    Ok(port)
}

fn banner(writable: bool, name: &str, port: u16) -> String {
    let rule = "=".repeat(58);
    let url = format!("http://{DOMAIN}:{port}");
    if writable {
        format!(
            "{rule}\n  🟢 PRESENTATION Mode Started (Interactive)\n  Session: {name}\n  URL: {url}\n{rule}\n  👉 Chrome: Can view AND type.\n  👉 You: Type in Chrome directly, or run 'tmux a -t bt-{name}'\n          in any terminal to mirror/type from Ghostty.\n{rule}"
        )
    } else {
        format!(
            "{rule}\n  🟢 SHARE Mode Started (Read-Only Chrome Client)\n  Session: {name}\n  URL: {url}\n{rule}\n  👉 Chrome: Read-only visual feed.\n  👉 You: Run 'tmux a -t bt-{name}' in any terminal to start typing!\n{rule}"
        )
    }
}

fn open_browser(url: &str) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = Command::new(opener)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn run(args: Vec<String>) -> anyhow::Result<()> {
    if cfg!(windows) {
        bail!("`magic term` is not supported on Windows (needs tmux and ttyd; try WSL)");
    }
    let action = match parse_args(&args) {
        Ok(a) => a,
        Err(msg) => bail!("{msg}\n\n{HELP}"),
    };
    let dir = state_dir();
    match action {
        Action::Help => println!("{HELP}"),
        Action::List => list_sessions(&dir),
        Action::Kill(Some(name)) => {
            validate_name(&name)?;
            kill_session(&dir, &name);
            println!("🔴 Session '{name}' stopped.");
        }
        Action::Kill(None) => kill_all(&dir),
        Action::Present(name) | Action::Share(name) => {
            let writable = matches!(parse_args(&args), Ok(Action::Present(_)));
            let port = start_backend(&dir, &name, writable)?;
            println!("{}", banner(writable, &name, port));
            open_browser(&format!("http://{DOMAIN}:{port}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_flags() {
        assert_eq!(parse_args(&v(&[])), Ok(Action::Help));
        assert_eq!(parse_args(&v(&["--help"])), Ok(Action::Help));
        assert_eq!(
            parse_args(&v(&["-p"])),
            Ok(Action::Present("presentation".into()))
        );
        assert_eq!(
            parse_args(&v(&["--share", "demo"])),
            Ok(Action::Share("demo".into()))
        );
        assert_eq!(parse_args(&v(&["-k"])), Ok(Action::Kill(None)));
        assert_eq!(
            parse_args(&v(&["--kill", "x"])),
            Ok(Action::Kill(Some("x".into())))
        );
        assert_eq!(parse_args(&v(&["-l"])), Ok(Action::List));
        assert!(parse_args(&v(&["--bogus"])).is_err());
    }

    #[test]
    fn cksum_matches_posix() {
        // `printf 'abc\n' | cksum` -> 1112837078 (coreutils)
        assert_eq!(cksum(b"abc\n"), 1_112_837_078);
        assert_eq!(cksum(b""), 4_294_967_295);
    }

    #[test]
    fn port_is_deterministic_and_in_range() {
        let p = base_port("presentation");
        assert_eq!(p, base_port("presentation"));
        assert!((BASE_PORT..BASE_PORT + 1000).contains(&p));
    }

    #[test]
    fn port_bumps_when_taken() {
        let start = base_port("demo") as u16;
        let got = find_free_port("demo", |p| p >= start + 2).unwrap();
        assert_eq!(got, start + 2);
        assert!(find_free_port("demo", |_| false).is_err());
    }

    #[test]
    fn bind_check_detects_taken_port() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(!port_is_free(port));
    }

    #[test]
    fn state_files_roundtrip() {
        let dir = std::env::temp_dir().join(format!("bt-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b"), "57800\n").unwrap();
        std::fs::write(dir.join("a"), "57801").unwrap();
        assert_eq!(read_port(&dir.join("b")), Some(57800));
        assert_eq!(read_port(&dir.join("a")), Some(57801));
        assert_eq!(read_port(&dir.join("missing")), None);
        assert_eq!(session_names(&dir), vec!["a", "b"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validates_names() {
        assert!(validate_name("demo-1").is_ok());
        assert!(validate_name("../x").is_err());
        assert!(validate_name("a b").is_err());
        assert!(validate_name(".hid").is_err());
    }
}
