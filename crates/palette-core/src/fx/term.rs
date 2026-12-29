//! `run_terminal`: a terminal window that shows the command and its output and stays open with
//! `[exit N]` until a key is pressed (as omarchy-show-commands does).

use super::{FxResult, command_string, home, spawn_detached};

/// Run by bash inside the terminal with the command as `$1`, so it needs no quoting of its own.
pub const SCRIPT: &str = r#"printf '$ %s\n\n' "$1"; eval "$1"; status=$?; echo; read -n 1 -s -r -p "[exit $status] Press any key to close""#;

/// Terminals tried when neither the settings nor `$TERMINAL` name one.
pub const FALLBACKS: &[&str] = &["ghostty", "foot", "kitty", "alacritty"];

/// The flag(s) a terminal wants before the program to run.
pub fn exec_flags(term: &str) -> &'static [&'static str] {
    let base = term.rsplit('/').next().unwrap_or(term);
    match base {
        "foot" | "kitty" => &[],
        "wezterm" => &["start", "--"],
        "gnome-terminal" | "tilix" => &["--"],
        _ => &["-e"],
    }
}

/// `configured` (palette.toml `terminal`), else `$TERMINAL`, else the first of [`FALLBACKS`] that
/// `which` finds. Words in the setting (`foot -a x`) are split on whitespace.
pub fn terminal_argv(
    configured: Option<&str>,
    env_terminal: Option<&str>,
    which: &dyn Fn(&str) -> bool,
) -> Option<Vec<String>> {
    let words = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
    configured
        .filter(|s| !s.trim().is_empty())
        .or(env_terminal.filter(|s| !s.trim().is_empty()))
        .map(words)
        .or_else(|| {
            FALLBACKS
                .iter()
                .find(|t| which(t))
                .map(|t| vec![t.to_string()])
        })
}

/// The full argv: terminal, exec flags, `bash -c SCRIPT magic-palette <command>`.
pub fn plan(term: &[String], argv: &[String]) -> FxResult<Vec<String>> {
    let cmd = command_string(argv);
    if cmd.trim().is_empty() {
        return Err("there is no command to run".into());
    }
    let first = term
        .first()
        .ok_or("no terminal found; set `terminal` in palette.toml or $TERMINAL")?;
    let mut v = term.to_vec();
    v.extend(exec_flags(first).iter().map(|s| s.to_string()));
    v.extend(["bash", "-c", SCRIPT, "magic-palette"].map(String::from));
    v.push(cmd);
    Ok(v)
}

pub fn on_path(prog: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()))
}

pub fn run_terminal(argv: &[String], configured: Option<&str>) -> FxResult<()> {
    let env = std::env::var("TERMINAL").ok();
    let term = terminal_argv(configured, env.as_deref(), &on_path)
        .ok_or("no terminal found; set `terminal` in palette.toml or $TERMINAL")?;
    spawn_detached(&plan(&term, argv)?, Some(&home()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn s(a: &[&str]) -> Vec<String> {
        a.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn terminal_choice() {
        let has = |names: &'static [&'static str]| move |t: &str| names.contains(&t);
        assert_eq!(
            terminal_argv(Some("foot -a x"), Some("kitty"), &has(&[])),
            Some(s(&["foot", "-a", "x"]))
        );
        assert_eq!(
            terminal_argv(None, Some("kitty"), &has(&[])),
            Some(s(&["kitty"]))
        );
        assert_eq!(
            terminal_argv(Some(" "), None, &has(&["foot", "kitty"])),
            Some(s(&["foot"]))
        );
        assert_eq!(
            terminal_argv(None, None, &has(&["alacritty"])),
            Some(s(&["alacritty"]))
        );
        assert_eq!(terminal_argv(None, None, &has(&[])), None);
    }

    #[test]
    fn plan_table() {
        let p = plan(&s(&["ghostty"]), &s(&["ls -la"])).unwrap();
        assert_eq!(
            p,
            [
                "ghostty",
                "-e",
                "bash",
                "-c",
                SCRIPT,
                "magic-palette",
                "ls -la"
            ]
        );
        assert_eq!(
            plan(&s(&["foot"]), &s(&["echo", "a b"])).unwrap()[1],
            "bash"
        );
        assert_eq!(
            plan(&s(&["wezterm"]), &s(&["x"])).unwrap()[1..3],
            ["start", "--"]
        );
        assert!(plan(&s(&["foot"]), &s(&["  "])).is_err());
        assert!(plan(&[], &s(&["x"])).is_err());
    }

    #[test]
    fn script_gets_the_command_as_one_argument() {
        // What the terminal runs, minus the pause: quotes and all.
        let out = Command::new("bash")
            .args([
                "-c",
                SCRIPT.split("; echo;").next().unwrap(),
                "magic-palette",
                "echo \"it's $((1 + 1))\"",
            ])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "$ echo \"it's $((1 + 1))\"\n\nit's 2\n"
        );
    }
}
