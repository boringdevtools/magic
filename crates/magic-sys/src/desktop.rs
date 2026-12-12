//! `.desktop` file parsing (pure).

/// `(Name, Exec basename)` of a `.desktop` file; `None` if hidden/unnamed.
pub fn parse_desktop(contents: &str) -> Option<(String, Option<String>)> {
    let mut in_entry = false;
    let (mut name, mut exec) = (None, None);
    for l in contents.lines() {
        let l = l.trim();
        if l.starts_with('[') {
            in_entry = l == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(v) = l.strip_prefix("Name=") {
            name.get_or_insert_with(|| v.to_string());
        } else if let Some(v) = l.strip_prefix("Exec=") {
            exec.get_or_insert_with(|| exec_basename(v));
        } else if l == "Hidden=true" {
            return None;
        }
    }
    Some((name?, exec.flatten()))
}

/// First real program of an Exec line (skips `env` and `VAR=x`); `None` for
/// flatpak/snap wrappers, which say nothing about the app's own exe.
fn exec_basename(exec: &str) -> Option<String> {
    let prog = exec
        .split_whitespace()
        .map(|t| t.trim_matches('"'))
        .find(|t| *t != "env" && !t.contains('='))?;
    let base = prog.rsplit('/').next()?.to_string();
    (!matches!(base.as_str(), "flatpak" | "snap" | "sh" | "bash")).then_some(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIREFOX: &str = "[Desktop Entry]\nName=Firefox\nName[de]=Feuerfuchs\nExec=env MOZ_X=1 /usr/lib/firefox/firefox %u\n\n[Desktop Action new-window]\nName=New Window\nExec=firefox --new-window\n";

    #[test]
    fn parse_desktop_entries() {
        assert_eq!(
            parse_desktop(FIREFOX),
            Some(("Firefox".into(), Some("firefox".into())))
        );
        assert_eq!(
            parse_desktop("[Desktop Entry]\nName=X\nHidden=true\n"),
            None
        );
        assert_eq!(
            parse_desktop("[Desktop Entry]\nName=Zoom\nExec=/usr/bin/flatpak run us.zoom.Zoom\n"),
            Some(("Zoom".into(), None))
        );
    }
}
