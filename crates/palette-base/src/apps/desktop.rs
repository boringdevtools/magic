//! `.desktop` entries for the `apps` mode: parsing, visibility rules and `Exec` field codes.
//! Pure (no IO); the scan lives in `mod.rs`.

/// One launchable application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    /// `firefox.desktop` (subdirectories joined with `-`).
    pub id: String,
    pub name: String,
    pub comment: String,
    pub icon: Option<String>,
    pub exec: String,
    pub terminal: bool,
    pub path: String,
    pub actions: Vec<AppAction>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppAction {
    pub id: String,
    pub name: String,
    pub exec: String,
}

/// Parse one file. `desktops` = `$XDG_CURRENT_DESKTOP` split on `:`. `None` = not shown:
/// not an Application, `NoDisplay`, `Hidden`, `OnlyShowIn` without us, `NotShowIn` with us, no
/// name or no `Exec`.
pub fn parse(id: &str, path: &str, text: &str, desktops: &[String]) -> Option<App> {
    let mut app = App {
        id: id.into(),
        name: String::new(),
        comment: String::new(),
        icon: None,
        exec: String::new(),
        terminal: false,
        path: path.into(),
        actions: Vec::new(),
    };
    let (mut kind, mut only, mut not): (Option<String>, Vec<String>, Vec<String>) =
        (None, Vec::new(), Vec::new());
    let mut order: Vec<String> = Vec::new();
    // section: None = ignored, Some("") = Desktop Entry, Some(x) = Desktop Action x
    let mut section: Option<String> = None;
    let mut acts: Vec<AppAction> = Vec::new();
    for l in text.lines() {
        let l = l.trim();
        if let Some(h) = l.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            section = if h == "Desktop Entry" {
                Some(String::new())
            } else {
                h.strip_prefix("Desktop Action ").map(|a| {
                    acts.push(AppAction {
                        id: a.into(),
                        name: String::new(),
                        exec: String::new(),
                    });
                    a.to_string()
                })
            };
            continue;
        }
        let (Some(sec), Some((k, v))) = (&section, l.split_once('=')) else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        if sec.is_empty() {
            let list = |v: &str| {
                v.split(';')
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect::<Vec<_>>()
            };
            match k {
                "Type" => kind = Some(v.into()),
                "Name" => app.name = v.into(),
                "Comment" if app.comment.is_empty() => app.comment = v.into(),
                "Icon" => app.icon = Some(v.into()),
                "Exec" => app.exec = v.into(),
                "Terminal" => app.terminal = v == "true",
                "NoDisplay" | "Hidden" if v == "true" => return None,
                "OnlyShowIn" => only = list(v),
                "NotShowIn" => not = list(v),
                "Actions" => order = list(v),
                _ => {}
            }
        } else if let Some(a) = acts.iter_mut().find(|a| a.id == *sec) {
            match k {
                "Name" => a.name = v.into(),
                "Exec" => a.exec = v.into(),
                _ => {}
            }
        }
    }
    let here = |l: &[String]| l.iter().any(|d| desktops.iter().any(|x| x == d));
    if kind.as_deref() != Some("Application")
        || app.name.is_empty()
        || app.exec.is_empty()
        || (!only.is_empty() && !here(&only))
        || here(&not)
    {
        return None;
    }
    acts.retain(|a| !a.name.is_empty() && !a.exec.is_empty() && order.contains(&a.id));
    acts.sort_by_key(|a| order.iter().position(|o| *o == a.id));
    app.actions = acts;
    Some(app)
}

/// Split an `Exec` value into words (double quotes, backslash escapes) and drop the field
/// codes (`%f %F %u %U %i %c %k …`); `%%` is a literal `%`. Empty = nothing to run.
pub fn exec_argv(exec: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let (mut cur, mut have, mut quoted) = (String::new(), false, false);
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                have = true;
            }
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() && !quoted => {
                if have {
                    words.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            c => {
                cur.push(c);
                have = true;
            }
        }
    }
    if have {
        words.push(cur);
    }
    words
        .into_iter()
        .filter_map(|w| {
            let mut out = String::new();
            let mut it = w.chars();
            while let Some(c) = it.next() {
                if c != '%' {
                    out.push(c);
                } else if it.next() == Some('%') {
                    out.push('%');
                }
            }
            // a word that was only a field code disappears
            (!out.is_empty() || w.is_empty()).then_some(out)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    fn entry(extra: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName=Foo\nExec=foo %U\n{extra}\n")
    }

    #[test]
    fn desktop_rules_table() {
        let hypr = d(&["Hyprland"]);
        let cases: &[(&str, bool)] = &[
            ("", true),
            ("NoDisplay=true", false),
            ("Hidden=true", false),
            ("OnlyShowIn=GNOME;KDE;", false),
            ("OnlyShowIn=GNOME;Hyprland;", true),
            ("NotShowIn=Hyprland;", false),
            ("NotShowIn=GNOME;", true),
        ];
        for (extra, shown) in cases.iter() {
            assert_eq!(
                parse("a.desktop", "/p", &entry(extra), &hypr).is_some(),
                *shown,
                "{extra}"
            );
        }
        assert!(
            parse(
                "a.desktop",
                "/p",
                "[Desktop Entry]\nType=Link\nName=x\nExec=x",
                &hypr
            )
            .is_none()
        );
        assert!(
            parse(
                "a.desktop",
                "/p",
                "[Desktop Entry]\nType=Application\nExec=x",
                &hypr
            )
            .is_none()
        );
    }

    #[test]
    fn desktop_actions_in_order() {
        let t = "[Desktop Entry]\nType=Application\nName=Foo\nExec=foo\nActions=b;a;\n\
                 [Desktop Action a]\nName=A\nExec=foo --a\n[Desktop Action b]\nName=B\nExec=foo --b\n";
        let app = parse("foo.desktop", "/p", t, &[]).unwrap();
        let ids: Vec<&str> = app.actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["b", "a"]);
    }

    #[test]
    fn exec_field_codes_stripped() {
        assert_eq!(exec_argv("firefox %u"), ["firefox"]);
        assert_eq!(
            exec_argv("env A=1 \"/opt/My App/run\" --x=%f %F 100%%"),
            ["env", "A=1", "/opt/My App/run", "--x=", "100%"]
        );
        assert_eq!(
            exec_argv("sh -c \"echo \\\"hi\\\"\" %i"),
            ["sh", "-c", "echo \"hi\""]
        );
        assert!(exec_argv("  %U ").is_empty());
    }
}
