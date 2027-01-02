//! `copy`: wl-copy (detached, outlives hide) → xclip → pbcopy.

use std::io::Write;
use std::path::Path;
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

/// [`copy`] for a password or a key: other clipboard programs (CopyQ, Klipper) see the mark
/// `x-kde-passwordManagerHint` and do not keep it.
pub fn copy_secret(text: &str) -> FxResult<()> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    copy_secret_with(&candidates(std::env::consts::OS, wayland), text, None)
}

/// Only `wl-copy` can set the mark, from 2.3.0 on. An older one refuses the flag and ends; then, as with the other
/// programs, the text is copied without it.
fn copy_secret_with(cands: &[Vec<String>], text: &str, path: Option<&str>) -> FxResult<()> {
    if cands.first().is_none_or(|c| c[0] != "wl-copy") {
        return copy_with(cands, text, path);
    }
    let mut cmd = Command::new("wl-copy");
    cmd.arg("--sensitive")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(p) = path {
        cmd.env("PATH", p);
    }
    let Ok(mut child) = cmd.spawn() else {
        return copy_with(cands, text, path);
    };
    // It goes to the background once it has the text, so this wait is short.
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    match child.wait() {
        Ok(s) if s.success() => Ok(()),
        _ => copy_with(cands, text, path),
    }
}

/// Programs that put a file's bytes on the clipboard as `mime` (stdin = the file). macOS:
/// `osascript` reads the file itself, PNG only.
pub fn file_candidates(os: &str, wayland: bool, mime: &str, file: &str) -> Vec<Vec<String>> {
    let c = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match os {
        "macos" if mime == "image/png" => {
            let f = file.replace('\\', "\\\\").replace('"', "\\\"");
            vec![c(&[
                "osascript",
                "-e",
                &format!("set the clipboard to (read (POSIX file \"{f}\") as «class PNGf»)"),
            ])]
        }
        "macos" | "windows" => Vec::new(),
        _ => {
            let wl = c(&["wl-copy", "--type", mime]);
            let x = c(&["xclip", "-selection", "clipboard", "-t", mime, "-i"]);
            if wayland { vec![wl, x] } else { vec![x, wl] }
        }
    }
}

/// [`copy_with`] for a file: its bytes go to the first candidate that starts (stdin).
pub fn copy_file_with(cands: &[Vec<String>], file: &Path, path: Option<&str>) -> FxResult<()> {
    let mut last = String::from("no clipboard tool for this type");
    for argv in cands {
        let Some((prog, args)) = argv.split_first() else {
            continue;
        };
        let f = std::fs::File::open(file)
            .map_err(|e| format!("could not read {}: {e}", file.display()))?;
        let mut cmd = Command::new(prog);
        cmd.args(args)
            .stdin(Stdio::from(f))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(p) = path {
            cmd.env("PATH", p);
        }
        match cmd.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
                return Ok(());
            }
            Err(e) => last = format!("could not run {prog} ({e}); is it installed?"),
        }
    }
    Err(last)
}

/// Put `file` on the clipboard as `mime` (images from the clipboard history).
pub fn copy_file(file: &Path, mime: &str) -> FxResult<()> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let f = file.to_string_lossy();
    copy_file_with(
        &file_candidates(std::env::consts::OS, wayland, mime, &f),
        file,
        None,
    )
}

/// One copy in several formats: `(MIME type, bytes)`, the best one first.
pub type Parts = Vec<(String, Vec<u8>)>;
type Offer = Box<dyn Fn(Parts) -> FxResult<()> + Send + Sync>;

/// Who can offer [`Parts`]: the daemon while it watches the clipboard. `wl-copy` has one format.
static OFFER: std::sync::Mutex<Option<Offer>> = std::sync::Mutex::new(None);

pub fn set_offer(offer: Option<Offer>) {
    *OFFER.lock().unwrap_or_else(|e| e.into_inner()) = offer;
}

/// All formats, or `text` alone where nobody can offer them.
pub fn copy_parts(parts: Parts, text: &str) -> FxResult<()> {
    let offer = OFFER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(Ok(())) = offer.as_ref().map(|f| f(parts)) {
        return Ok(());
    }
    drop(offer);
    copy(text)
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

    /// What `wl-copy` got, once it wrote: its arguments, then the text.
    fn got(out: &Path) -> Option<String> {
        for _ in 0..100 {
            if let Ok(s) = std::fs::read_to_string(out) {
                return Some(s);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        None
    }

    #[test]
    fn a_secret_is_marked_for_other_clipboard_programs() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("out");
        let body = format!(
            "(echo \"$*\"; cat) > {0}.new; mv {0}.new {0}",
            out.display()
        );
        fake(t.path(), "wl-copy", &body);
        let path = format!("{}:/usr/bin:/bin", t.path().display());
        copy_secret_with(&candidates("linux", true), "hunter2", Some(&path)).unwrap();
        assert_eq!(got(&out).unwrap(), "--sensitive\nhunter2");
    }

    #[test]
    fn a_secret_is_copied_without_the_mark_by_an_old_wl_copy() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("out");
        let body = format!(
            "[ $# = 0 ] || exit 1; (echo old; cat) > {0}.new; mv {0}.new {0}",
            out.display()
        );
        fake(t.path(), "wl-copy", &body);
        let path = format!("{}:/usr/bin:/bin", t.path().display());
        // Longer than a pipe holds: the old one ends without reading it.
        let text = "x".repeat(200_000);
        copy_secret_with(&candidates("linux", true), &text, Some(&path)).unwrap();
        assert_eq!(got(&out).unwrap(), format!("old\n{text}"));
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

    #[test]
    fn file_candidates_carry_the_type() {
        assert_eq!(
            file_candidates("linux", true, "image/png", "/f")[0],
            ["wl-copy", "--type", "image/png"]
        );
        assert_eq!(
            file_candidates("linux", false, "image/jpeg", "/f")[0],
            ["xclip", "-selection", "clipboard", "-t", "image/jpeg", "-i"]
        );
        let mac = file_candidates("macos", false, "image/png", "/a \"b\".png");
        assert!(
            mac[0][2].contains(r#"POSIX file "/a \"b\".png""#),
            "{mac:?}"
        );
        assert!(file_candidates("macos", false, "image/gif", "/f").is_empty());
    }

    #[test]
    fn copy_file_pipes_the_bytes() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("out");
        let src = t.path().join("in.png");
        std::fs::write(&src, b"\x89PNG\0bytes").unwrap();
        fake(
            t.path(),
            "wl-copy",
            &format!("echo \"$2\" > {0}.type; cat > {0}", out.display()),
        );
        let path = format!("{}:/usr/bin:/bin", t.path().display());
        let cands = file_candidates("linux", true, "image/png", "");
        copy_file_with(&cands[..1], &src, Some(&path)).unwrap();
        for _ in 0..100 {
            if std::fs::read(&out).is_ok_and(|b| b == b"\x89PNG\0bytes") {
                let ty = std::fs::read_to_string(t.path().join("out.type")).unwrap();
                assert_eq!(ty.trim(), "image/png");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("bytes not delivered");
    }
}
