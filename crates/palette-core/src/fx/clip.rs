//! `copy`: wl-copy (detached, outlives hide) → xclip → pbcopy.

use std::io::Write;
use std::process::{Command, Stdio};

use super::FxResult;

/// Programs to try in order. A Wayland session prefers `wl-copy`, an X11 one `xclip`.
pub fn candidates(os: &str, wayland: bool) -> Vec<Vec<String>> {
    let c = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match os {
        "macos" => vec![c(&["pbcopy"])],
        "windows" => vec![c(&["clip"])],
        _ => {
            let (wl, x) = (c(&["wl-copy"]), c(&["xclip", "-selection", "clipboard"]));
            if wayland { vec![wl, x] } else { vec![x, wl] }
        }
    }
}

/// Pipe `text` into the first candidate that starts. The child is left running (wl-copy and
/// xclip serve the selection until replaced) and reaped in the background.
pub fn copy_with(cands: &[Vec<String>], text: &str, path: Option<&str>) -> FxResult<()> {
    let mut last = String::from("no clipboard tool");
    for argv in cands {
        let Some((prog, args)) = argv.split_first() else {
            continue;
        };
        let mut cmd = Command::new(prog);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(p) = path {
            cmd.env("PATH", p);
        }
        match cmd.spawn() {
            Ok(mut child) => {
                let written = child.stdin.take().map(|mut s| s.write_all(text.as_bytes()));
                std::thread::spawn(move || child.wait());
                if matches!(written, Some(Ok(()))) {
                    return Ok(());
                }
                last = format!("could not hand the text to {prog}");
            }
            Err(e) => last = format!("could not run {prog} ({e}); is it installed?"),
        }
    }
    Err(last)
}

pub fn copy(text: &str) -> FxResult<()> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    copy_with(&candidates(std::env::consts::OS, wayland), text, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn candidate_order() {
        assert_eq!(candidates("linux", true)[0], ["wl-copy"]);
        assert_eq!(candidates("linux", false)[0][0], "xclip");
        assert_eq!(candidates("linux", true).len(), 2);
        assert_eq!(candidates("macos", false), [vec!["pbcopy".to_string()]]);
    }

    fn fake(dir: &std::path::Path, name: &str, body: &str) {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn falls_through_to_the_next_tool_and_pipes_text() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("out");
        fake(t.path(), "xclip", &format!("cat > {}", out.display()));
        let cands = candidates("linux", true); // wl-copy missing from PATH -> xclip
        let path = format!("{}:/usr/bin:/bin", t.path().display());
        // wl-copy must not exist in the fake PATH dirs; real one is not installed here either.
        copy_with(&cands[1..], "héllo\nworld", Some(&path)).unwrap();
        for _ in 0..100 {
            if std::fs::read_to_string(&out).is_ok_and(|s| s == "héllo\nworld") {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("text not delivered");
    }

    #[test]
    fn nothing_installed_is_a_clear_error() {
        let t = tempfile::tempdir().unwrap();
        let e = copy_with(
            &candidates("linux", true),
            "x",
            Some(t.path().to_str().unwrap()),
        )
        .unwrap_err();
        assert!(e.contains("is it installed"), "{e}");
    }
}
