//! Mock fixture: stub programs and seeded host files (owner: L2 mock).

/// (program name, sh script) — written 0755 into <root>/bin.
pub const BIN: &[(&str, &str)] = &[
    (
        "alacritty",
        include_str!("../../fixtures/mock/bin/alacritty"),
    ),
    ("foot", include_str!("../../fixtures/mock/bin/foot")),
    ("ghostty", include_str!("../../fixtures/mock/bin/ghostty")),
    ("gh", include_str!("../../fixtures/mock/bin/gh")),
    ("git", include_str!("../../fixtures/mock/bin/git")),
    ("kitty", include_str!("../../fixtures/mock/bin/kitty")),
    ("magic", include_str!("../../fixtures/mock/bin/magic")),
    ("nmcli", include_str!("../../fixtures/mock/bin/nmcli")),
    (
        "notify-send",
        include_str!("../../fixtures/mock/bin/notify-send"),
    ),
    ("open", include_str!("../../fixtures/mock/bin/open")),
    (
        "powerprofilesctl",
        include_str!("../../fixtures/mock/bin/powerprofilesctl"),
    ),
    ("hyprctl", include_str!("../../fixtures/mock/bin/hyprctl")),
    ("loginctl", include_str!("../../fixtures/mock/bin/loginctl")),
    ("swaymsg", include_str!("../../fixtures/mock/bin/swaymsg")),
    (
        "systemctl",
        include_str!("../../fixtures/mock/bin/systemctl"),
    ),
    ("uwsm", include_str!("../../fixtures/mock/bin/uwsm")),
    ("wtype", include_str!("../../fixtures/mock/bin/wtype")),
    ("ydotool", include_str!("../../fixtures/mock/bin/ydotool")),
    ("wl-copy", include_str!("../../fixtures/mock/bin/wl-copy")),
    ("wl-paste", include_str!("../../fixtures/mock/bin/wl-paste")),
    ("xclip", include_str!("../../fixtures/mock/bin/xclip")),
    ("xdg-open", include_str!("../../fixtures/mock/bin/xdg-open")),
];

/// (path relative to the mock root, content)
pub const HOME: &[(&str, &str)] = &[
    (
        "home/notes/palette-roadmap.md",
        include_str!("../../fixtures/mock/home/notes/palette-roadmap.md"),
    ),
    (
        "home/notes/release-checklist.md",
        include_str!("../../fixtures/mock/home/notes/release-checklist.md"),
    ),
    (
        "home/notes/standup.txt",
        include_str!("../../fixtures/mock/home/notes/standup.txt"),
    ),
    (
        "home/.config/eee/history",
        include_str!("../../fixtures/mock/home/.config/eee/history"),
    ),
    (
        "home/.config/eee/counts",
        include_str!("../../fixtures/mock/home/.config/eee/counts"),
    ),
    (
        "home/.config/kaihuman/claude-usage.conf",
        include_str!("../../fixtures/mock/home/.config/kaihuman/claude-usage.conf"),
    ),
    (
        "home/.claude/.credentials.json",
        include_str!("../../fixtures/mock/home/.claude/.credentials.json"),
    ),
    (
        "home/.local/share/applications/org.mock.Editor.desktop",
        include_str!("../../fixtures/mock/home/.local/share/applications/org.mock.Editor.desktop"),
    ),
    (
        "home/.local/share/applications/org.mock.Browser.desktop",
        include_str!("../../fixtures/mock/home/.local/share/applications/org.mock.Browser.desktop"),
    ),
    (
        "home/.local/share/applications/org.mock.Top.desktop",
        include_str!("../../fixtures/mock/home/.local/share/applications/org.mock.Top.desktop"),
    ),
    (
        "home/.local/share/applications/org.mock.Hidden.desktop",
        include_str!("../../fixtures/mock/home/.local/share/applications/org.mock.Hidden.desktop"),
    ),
    (
        "home/Documents/meeting-notes.md",
        include_str!("../../fixtures/mock/home/Documents/meeting-notes.md"),
    ),
    (
        "home/Documents/budget-2027.txt",
        include_str!("../../fixtures/mock/home/Documents/budget-2027.txt"),
    ),
    // github (`>pr`): one watch over the fake `gh`'s repos.
    (
        "config/magic/github.toml",
        include_str!("../../fixtures/mock/config/magic/github.toml"),
    ),
    // claude_code (`>c`, main search): two presets.
    (
        "config/magic/claude.toml",
        include_str!("../../fixtures/mock/config/magic/claude.toml"),
    ),
    // find (`>gr`): a second default folder.
    (
        "home/notes/ideas.md",
        include_str!("../../fixtures/mock/home/notes/ideas.md"),
    ),
];

/// Env vars to set for the daemon, values may contain `{root}` (mock root dir) and `{api}` (fake
/// HTTP base URL like `http://127.0.0.1:1234`: DeepL at `{api}/deepl`, Claude at `{api}/claude`).
pub const ENV: &[(&str, &str)] = &[
    ("EEE_HISTORY_FILE", "{root}/home/.config/eee/history"),
    ("EEE_COUNTS_FILE", "{root}/home/.config/eee/counts"),
    (
        "OMARCHY_CLAUDE_USAGE_CONF",
        "{root}/home/.config/kaihuman/claude-usage.conf",
    ),
    ("MAGIC_PALETTE_CLAUDE_API", "{api}/claude"),
    ("MAGIC_PALETTE_DEEPL_URL", "{api}/deepl/v2/translate"),
    ("DEEPL_AUTH_KEY", "mock-key"),
    ("MAGIC_PALETTE_MOCK_LOG", "{root}/mock.log"),
    ("MAGIC_PALETTE_MOCK_STATE", "{root}/state"),
    ("TERMINAL", "foot"),
    // calc currency: fake Frankfurter on the mock server.
    ("MAGIC_PALETTE_RATES_URL", "{api}/rates/latest?base=EUR"),
    // apps: only the seeded .desktop files, never the host's.
    ("XDG_DATA_DIRS", "{root}/home/.local/share"),
    // windows/system/apps: the fake hyprctl answers (never the real compositor).
    ("HYPRLAND_INSTANCE_SIGNATURE", "mock"),
    ("XDG_CURRENT_DESKTOP", "Hyprland"),
    // eee/ee modes: the stub `magic`, never the real one beside the daemon.
    ("MAGIC_PALETTE_MAGIC_BIN", "{root}/bin/magic"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::{Command, Stdio};

    #[test]
    fn bin_matches_the_files_on_disk() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/mock/bin");
        let on_disk: BTreeSet<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        let listed: BTreeSet<String> = BIN.iter().map(|(n, _)| n.to_string()).collect();
        assert_eq!(on_disk, listed);
        for (_, s) in BIN {
            assert!(s.starts_with("#!/bin/sh\n"));
        }
    }

    fn run(root: &Path, prog: &str, args: &[&str], stdin: &str) -> String {
        let mut c = Command::new("sh")
            .arg(root.join("bin").join(prog))
            .args(args)
            .env("MAGIC_PALETTE_MOCK_LOG", root.join("log"))
            .env("MAGIC_PALETTE_MOCK_STATE", root.join("state"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = c.wait_with_output().unwrap();
        assert!(out.status.success(), "{prog} {args:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn install(root: &Path) {
        std::fs::create_dir_all(root.join("bin")).unwrap();
        for (n, s) in BIN {
            let p = root.join("bin").join(n);
            std::fs::write(&p, s).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn every_stub_runs_and_logs() {
        let t = tempfile::tempdir().unwrap();
        install(t.path());
        for (n, _) in BIN {
            run(t.path(), n, &["a", "b c"], "");
        }
        let log = std::fs::read_to_string(t.path().join("log")).unwrap();
        assert_eq!(log.lines().count(), BIN.len());
        assert!(log.contains("xdg-open a b c\n"));
    }

    #[test]
    fn clipboard_and_power_keep_state() {
        let t = tempfile::tempdir().unwrap();
        install(t.path());
        let p = t.path();
        run(p, "wl-copy", &[], "hello");
        assert_eq!(run(p, "wl-paste", &[], ""), "hello");
        run(p, "xclip", &["-selection", "clipboard"], "again");
        assert_eq!(run(p, "xclip", &["-o"], ""), "again");
        assert_eq!(run(p, "powerprofilesctl", &["get"], "").trim(), "balanced");
        run(p, "powerprofilesctl", &["set", "power-saver"], "");
        assert_eq!(
            run(p, "powerprofilesctl", &["get"], "").trim(),
            "power-saver"
        );
        let list = run(p, "powerprofilesctl", &["list"], "");
        assert!(list.contains("* power-saver:") && list.contains("  performance:"));
    }

    #[test]
    fn nmcli_output_has_the_shape_the_wifi_mode_reads() {
        let t = tempfile::tempdir().unwrap();
        install(t.path());
        let n = |a: &[&str]| run(t.path(), "nmcli", a, "");
        assert_eq!(n(&["-t", "-f", "WIFI", "radio"]).trim(), "enabled");
        let profiles = n(&["-t", "-f", "NAME,TYPE", "connection", "show"]);
        assert!(profiles.contains("Harbor-5G:802-11-wireless\n"));
        let fields = "IN-USE,SSID,SIGNAL,SECURITY";
        let list = n(&[
            "-t", "-f", fields, "device", "wifi", "list", "--rescan", "no",
        ]);
        assert_eq!(list.lines().count(), 6);
        for l in list.lines() {
            assert_eq!(l.replace("\\:", "").matches(':').count(), 3, "{l}");
        }
        assert!(list.starts_with("*:Harbor-5G:88:WPA2\n"));
        assert!(list.contains(":Studio\\:2.4:72:WPA3\n"));
        n(&["-w", "30", "device", "wifi", "connect", "Cafe Nimbus"]);
        let list = n(&["-t", "-f", fields, "device", "wifi", "list"]);
        assert!(list.contains("*:Cafe Nimbus:47:"));
        n(&["radio", "wifi", "off"]);
        assert_eq!(n(&["-t", "-f", "WIFI", "radio"]).trim(), "disabled");
    }

    #[test]
    fn seeded_files_parse() {
        let get = |p: &str| HOME.iter().find(|(n, _)| *n == p).unwrap().1;
        let repos = palette_base::claude::code::parse_history(get("home/.config/eee/history"));
        assert_eq!(repos.len(), 4);
        assert!(palette_base::claude::code::is_repo_name(&repos[0]));
        serde_json::from_str::<serde_json::Value>(get("home/.claude/.credentials.json")).unwrap();
    }
}
