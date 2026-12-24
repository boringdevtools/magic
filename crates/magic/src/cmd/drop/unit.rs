//! The systemd user unit `magic-drop.service` (D14).

use std::path::Path;

use anyhow::{Context, Result, bail};

/// An absolute UTF-8 path without control characters (a newline would add directives).
pub(crate) fn plain(path: &Path) -> Result<&str> {
    path.to_str()
        .filter(|p| p.starts_with('/') && !p.chars().any(char::is_control))
        .with_context(|| format!("cannot put this path into a systemd unit: {path:?}"))
}

/// A quoted word: C-style escapes for the quotes, `%%` for the specifier character.
pub(crate) fn quoted(path: &str) -> String {
    let escaped = path
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

/// The unit for `exe drop run`, writing only to `dir` and `state`.
pub fn unit_text(exe: &Path, dir: &Path, state: &Path) -> Result<String> {
    let exe = plain(exe)?;
    // systemd rejects these in an executable path, escaped or not.
    if exe.contains(['"', '\'', '\\']) {
        bail!("systemd cannot run a program from this path, move magic: {exe:?}");
    }
    // A private /tmp would hide a drop folder in there.
    let private_tmp = if dir.starts_with("/tmp") || dir.starts_with("/var/tmp") {
        "no"
    } else {
        "yes"
    };
    // `:` turns off `$` expansion: `$$` would stay as two characters in the program path.
    Ok(format!(
        "[Unit]\nDescription=magic drop: receive files from an iPhone\n\
         After=network-online.target\n\n\
         [Service]\nExecStart=:{} drop run\nRestart=on-failure\nRestartSec=30\n\
         NoNewPrivileges=yes\nProtectSystem=strict\nProtectHome=read-only\n\
         ReadWritePaths={} {}\nPrivateTmp={private_tmp}\n\
         RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX\nUMask=0077\n\n\
         [Install]\nWantedBy=default.target\n",
        quoted(exe),
        quoted(plain(dir)?),
        quoted(plain(state)?),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(exe: &str, dir: &str) -> Result<String> {
        unit_text(Path::new(exe), Path::new(dir), Path::new("/s/magic/drop"))
    }

    #[test]
    fn unit() {
        assert_eq!(
            text("/usr/bin/magic", "/home/a/Downloads").unwrap(),
            "[Unit]\nDescription=magic drop: receive files from an iPhone\n\
             After=network-online.target\n\n\
             [Service]\nExecStart=:\"/usr/bin/magic\" drop run\nRestart=on-failure\nRestartSec=30\n\
             NoNewPrivileges=yes\nProtectSystem=strict\nProtectHome=read-only\n\
             ReadWritePaths=\"/home/a/Downloads\" \"/s/magic/drop\"\nPrivateTmp=yes\n\
             RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX\nUMask=0077\n\n\
             [Install]\nWantedBy=default.target\n"
        );
    }

    #[test]
    fn a_folder_in_tmp_stays_visible() {
        assert!(
            text("/x/magic", "/tmp/in")
                .unwrap()
                .contains("PrivateTmp=no\n")
        );
        assert!(
            text("/x/magic", "/tmpfoo")
                .unwrap()
                .contains("PrivateTmp=yes\n")
        );
    }

    /// Spaces stay inside the quotes, `%` is a specifier, `:` stops `$` expansion.
    #[test]
    fn paths_are_escaped() {
        let t = text("/o p/100%/$x/magic", "/h/a b \"c\" 'd' \\e %h $f").unwrap();
        assert!(
            t.contains("ExecStart=:\"/o p/100%%/$x/magic\" drop run\n"),
            "{t}"
        );
        assert!(
            t.contains("ReadWritePaths=\"/h/a b \\\"c\\\" 'd' \\\\e %%h $f\" "),
            "{t}"
        );
    }

    /// systemd refuses these in an executable path; a newline would add directives.
    #[test]
    fn unusable_paths_are_errors() {
        for exe in ["/a\"b", "/a'b", "/a\\b", "/a\nb", "magic"] {
            assert!(text(exe, "/d").is_err(), "{exe:?}");
        }
        for dir in ["/a\nExecStart=/bin/sh", "rel"] {
            assert!(text("/x/magic", dir).is_err(), "{dir:?}");
        }
    }
}
