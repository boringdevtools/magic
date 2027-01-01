//! Copy / save the PNG. Pure parts: the copy command, the file name and a free path.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Clipboard command reading the PNG on stdin: Wayland `wl-copy`, else X11 `xclip`.
pub fn copy_cmd(wayland: bool, have: impl Fn(&str) -> bool) -> Option<Vec<&'static str>> {
    if wayland && have("wl-copy") {
        Some(vec!["wl-copy", "--type", "image/png"])
    } else if have("xclip") {
        Some(vec![
            "xclip",
            "-selection",
            "clipboard",
            "-t",
            "image/png",
            "-i",
        ])
    } else {
        None
    }
}

/// `<dir>/<stamp>.png`, or `<stamp>-2.png`, `-3`… when taken.
pub fn free_path(dir: &Path, stamp: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let first = dir.join(format!("{stamp}.png"));
    if !exists(&first) {
        return first;
    }
    (2..)
        .map(|n| dir.join(format!("{stamp}-{n}.png")))
        .find(|p| !exists(p))
        .unwrap_or(first)
}

/// strftime via `date` (local time); falls back to the format text on failure.
pub fn stamp(fmt: &str) -> String {
    Command::new("date")
        .arg(format!("+{fmt}"))
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().replace('/', "-"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "screenshot".into())
}

pub fn copy(png: &Path) -> anyhow::Result<()> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let argv = copy_cmd(wayland, crate::cmd::common::have)
        .ok_or_else(|| anyhow::anyhow!("no clipboard tool (install wl-clipboard or xclip)"))?;
    let file = std::fs::File::open(png)?;
    let st = Command::new(argv[0])
        .args(&argv[1..])
        .stdin(file)
        .stdout(Stdio::null())
        .status()
        .map_err(|e| anyhow::anyhow!("run {}: {e}", argv[0]))?;
    if !st.success() {
        anyhow::bail!("{} failed", argv[0]);
    }
    Ok(())
}

/// Copies `data` as `kind`.
pub fn copy_as(kind: &str, data: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let mut child = Command::new("wl-copy")
        .args(["--type", kind])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| anyhow::anyhow!("run wl-copy: {e} (install wl-clipboard)"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(data)?;
    }
    if !child.wait()?.success() {
        anyhow::bail!("wl-copy failed");
    }
    Ok(())
}

/// Copy `png` to a free path in `dir`; returns that path.
pub fn save(png: &Path, dir: &Path, stamp: &str) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let to = free_path(dir, stamp, |p| p.exists());
    // fs::write, not fs::copy: the temp capture is 0600, the saved file gets the umask default.
    std::fs::write(&to, std::fs::read(png)?)?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_choice() {
        let all = |_: &str| true;
        assert_eq!(copy_cmd(true, all).unwrap()[0], "wl-copy");
        assert_eq!(copy_cmd(false, all).unwrap()[0], "xclip");
        assert_eq!(copy_cmd(true, |b| b == "xclip").unwrap()[0], "xclip");
        assert!(copy_cmd(true, |_| false).is_none());
    }

    #[test]
    fn free_path_counts_up() {
        let d = Path::new("/d");
        assert_eq!(free_path(d, "s", |_| false), Path::new("/d/s.png"));
        let taken = [PathBuf::from("/d/s.png"), PathBuf::from("/d/s-2.png")];
        assert_eq!(
            free_path(d, "s", |p| taken.iter().any(|t| t == p)),
            Path::new("/d/s-3.png")
        );
    }

    #[test]
    fn stamp_formats() {
        let s = stamp("%Y");
        assert_eq!(s.len(), 4, "{s}");
        assert_eq!(stamp("a/b"), "a-b");
    }

    #[test]
    fn save_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("in.png");
        std::fs::write(&src, b"x").unwrap();
        let out = d.path().join("out");
        assert_eq!(save(&src, &out, "s").unwrap(), out.join("s.png"));
        assert_eq!(save(&src, &out, "s").unwrap(), out.join("s-2.png"));
    }
}
