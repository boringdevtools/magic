//! `notify`: notify-send / osascript. Best effort.

use super::spawn_detached;

pub fn notify_argv(os: &str, title: &str, body: &str) -> Vec<String> {
    let s = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    match os {
        "macos" => {
            let esc = |t: &str| t.replace('\\', "\\\\").replace('"', "\\\"");
            let script = format!(
                "display notification \"{}\" with title \"{}\"",
                esc(body),
                esc(title)
            );
            vec!["osascript".into(), "-e".into(), script]
        }
        "windows" => Vec::new(),
        _ => {
            let mut v = s(&["notify-send", "--app-name=magic-palette"]);
            v.push(title.into());
            v.push(body.into());
            v
        }
    }
}

/// Never fails: the overlay may be hidden and no notification daemon may run.
pub fn notify(title: &str, body: &str) {
    let argv = notify_argv(std::env::consts::OS, title, body);
    if !argv.is_empty() {
        let _ = spawn_detached(&argv, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_table() {
        assert_eq!(
            notify_argv("linux", "t", "✓ done"),
            ["notify-send", "--app-name=magic-palette", "t", "✓ done"]
        );
        assert_eq!(
            notify_argv("macos", "T\"", "b\\")[2],
            "display notification \"b\\\\\" with title \"T\\\"\""
        );
        assert!(notify_argv("windows", "t", "b").is_empty());
    }
}
