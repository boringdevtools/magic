//! `>c` session launcher, pure parts: a [`Session`] (profile, local|cloud, model, repo), the
//! recents file `$XDG_STATE_HOME/magic/palette/claude-sessions.json` (`{"v":1,"sessions":[…]}`,
//! most recent first, at most [`CAP`], written 0600 atomically) and the argv each launch runs.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::code::claude_code_url;

pub const FILE: &str = "claude-sessions.json";
pub const CAP: usize = 20;
/// Model choices besides "default" (no `--model`) and the profile's own model.
pub const MODELS: &[&str] = &["opus", "sonnet", "haiku"];

/// One launch combination. `profile` None = no profiles configured (Claude's default dir).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Session {
    pub profile: Option<String>,
    pub cloud: bool,
    /// Local only; None = Claude's default model.
    pub model: Option<String>,
    pub repo: String,
    /// Preset launches only (keys left out of the JSON when None, so older entries keep their
    /// key): the preset name (title), the local directory (`repo` is then the configured text),
    /// the prompt the typed text is appended to, the cloud Chrome profile override.
    pub preset: Option<String>,
    pub dir: Option<String>,
    pub prompt: Option<String>,
    pub chrome: Option<String>,
}

impl Session {
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "profile": self.profile,
            "where": if self.cloud { "cloud" } else { "local" },
            "model": self.model,
            "repo": self.repo,
        });
        for (k, x) in [
            ("preset", &self.preset),
            ("dir", &self.dir),
            ("prompt", &self.prompt),
            ("chrome", &self.chrome),
        ] {
            if let Some(x) = x {
                v[k] = json!(x);
            }
        }
        v
    }

    /// The prompt for this launch: the preset's prompt, a space, then `typed`.
    pub fn full_prompt(&self, typed: &str) -> String {
        palette_core::claude_conf::join_prompt(self.prompt.as_deref().unwrap_or_default(), typed)
    }

    pub fn from_json(v: &Value) -> Option<Session> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
        let cloud = match v.get("where")?.as_str()? {
            "cloud" => true,
            "local" => false,
            _ => return None,
        };
        let repo = s("repo").filter(|r| !r.is_empty())?;
        Some(Session {
            profile: s("profile"),
            cloud,
            model: if cloud { None } else { s("model") },
            repo,
            preset: s("preset"),
            dir: if cloud { None } else { s("dir") },
            prompt: s("prompt"),
            chrome: if cloud { s("chrome") } else { None },
        })
    }

    /// Stable key (item id suffix).
    pub fn key(&self) -> String {
        self.to_json().to_string()
    }

    /// `work · local · opus · owner/repo` (profile left out when there is none).
    pub fn title(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if let Some(p) = &self.preset {
            parts.push(p);
        }
        if let Some(p) = &self.profile {
            parts.push(p);
        }
        parts.push(if self.cloud { "cloud" } else { "local" });
        if !self.cloud {
            parts.push(self.model.as_deref().unwrap_or("default"));
        }
        parts.push(&self.repo);
        parts.join(" · ")
    }
}

pub fn parse(text: &str) -> Vec<Session> {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get("sessions")?.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(Session::from_json)
        .collect()
}

pub fn render(list: &[Session]) -> String {
    json!({"v": 1, "sessions": list.iter().map(Session::to_json).collect::<Vec<_>>()}).to_string()
}

/// `s` moved (or added) to the front, capped.
pub fn record(list: &mut Vec<Session>, s: Session) {
    list.retain(|x| *x != s);
    list.insert(0, s);
    list.truncate(CAP);
}

pub fn load(path: &Path) -> Vec<Session> {
    std::fs::read_to_string(path)
        .map(|t| parse(&t))
        .unwrap_or_default()
}

pub fn save(path: &Path, list: &[Session]) -> std::io::Result<()> {
    crate::clipboard::store::write_private(path, render(list).as_bytes())
}

/// Terminal argv for a local session: `cd <dir>`, then
/// `[env CLAUDE_CONFIG_DIR=<config_dir>] claude [--model <m>] [<prompt>]` (the host quotes each
/// word). `config_dir` None = Claude's default dir (no env).
pub fn local_argv(
    dir: &Path,
    config_dir: Option<&Path>,
    model: Option<&str>,
    prompt: &str,
) -> Vec<String> {
    let mut v: Vec<String> = ["sh", "-c", "cd \"$1\" && shift && exec \"$@\"", "sh"]
        .map(String::from)
        .to_vec();
    v.push(dir.display().to_string());
    if let Some(c) = config_dir {
        v.push("env".into());
        v.push(format!("CLAUDE_CONFIG_DIR={}", c.display()));
    }
    v.push("claude".into());
    if let Some(m) = model {
        v.push("--model".into());
        v.push(m.into());
    }
    if !prompt.is_empty() {
        v.push(prompt.into());
    }
    v
}

/// `CLAUDE_CONFIG_DIR` for a profile dir: None when it is the default `~/.claude`.
pub fn config_env(config_dir: &str, home: &Path) -> Option<PathBuf> {
    let d = palette_core::claude_conf::expand_home(config_dir, home);
    (d != home.join(".claude") && d != home.join(".claude/")).then_some(d)
}

/// Background argv opening `url` in a Chrome profile: the configured browser, else the first
/// of [`palette_core::claude_conf::CHROME_BINS`] on PATH; None = no browser found (the caller
/// opens the url the default way).
pub fn chrome_argv(
    url: &str,
    chrome_profile: &str,
    chrome_bin: Option<&str>,
    which: &dyn Fn(&str) -> bool,
) -> Option<Vec<String>> {
    let bin = match chrome_bin {
        Some(b) if !b.trim().is_empty() => b.to_string(),
        _ => palette_core::claude_conf::CHROME_BINS
            .iter()
            .find(|b| which(b))?
            .to_string(),
    };
    Some(
        ["sh", "-c", DETACH]
            .map(String::from)
            .into_iter()
            .chain([
                bin,
                format!("--profile-directory={chrome_profile}"),
                url.into(),
            ])
            .collect(),
    )
}

/// Starts `"$0" "$@"` detached (`setsid -f`, else a background subshell) so the host's
/// `run_background` returns at once instead of waiting for the browser; the arguments are
/// never part of the script.
pub const DETACH: &str = r#"setsid -f "$0" "$@" >/dev/null 2>&1 || ("$0" "$@" >/dev/null 2>&1 &)"#;

/// Cloud url for a session.
pub fn cloud_url(repo: &str, prompt: &str) -> String {
    claude_code_url(repo, prompt, "main")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(p: Option<&str>, cloud: bool, m: Option<&str>, r: &str) -> Session {
        Session {
            profile: p.map(String::from),
            cloud,
            model: m.map(String::from),
            repo: r.into(),
            ..Session::default()
        }
    }

    #[test]
    fn preset_sessions_round_trip_and_old_keys_stay() {
        let plain = s(Some("w"), false, None, "o/r");
        assert!(!plain.key().contains("preset"));
        let p = Session {
            preset: Some("demo".into()),
            dir: Some("/src/demo".into()),
            prompt: Some("/skill".into()),
            ..s(None, false, Some("opus"), "~/src/demo")
        };
        let back = parse(&render(std::slice::from_ref(&p)));
        assert_eq!(back, std::slice::from_ref(&p));
        assert_eq!(p.title(), "demo · local · opus · ~/src/demo");
        assert_eq!(p.full_prompt(" go "), "/skill go");
        assert_eq!(plain.full_prompt(" go "), "go");
    }

    #[test]
    fn local_argv_keeps_user_text_out_of_the_script() {
        let text = r#"say "hi" $HOME `id` $(rm -rf /) 'x'"#;
        let v = local_argv(Path::new("/r d"), None, None, text);
        assert_eq!(v[2], "cd \"$1\" && shift && exec \"$@\"");
        assert_eq!(v[4..], ["/r d", "claude", text]);
        let url = cloud_url("o/r", text);
        let argv = chrome_argv(&url, "P", Some("chromium"), &|_| false).unwrap();
        assert_eq!(argv[2], DETACH);
        assert_eq!(argv[5], url);
        assert!(!url.contains(['"', '$', '`', ' ']));
    }

    #[test]
    fn titles() {
        assert_eq!(
            s(Some("work"), false, Some("opus"), "o/r").title(),
            "work · local · opus · o/r"
        );
        assert_eq!(s(None, false, None, "o/r").title(), "local · default · o/r");
        assert_eq!(s(Some("w"), true, None, "o/r").title(), "w · cloud · o/r");
    }

    #[test]
    fn store_round_trip_dedupe_and_cap() {
        let mut l = Vec::new();
        for i in 0..25 {
            record(&mut l, s(None, i % 2 == 0, None, &format!("o/{i}")));
        }
        assert_eq!(l.len(), CAP);
        assert_eq!(l[0].repo, "o/24");
        record(&mut l, s(None, true, None, "o/10"));
        assert_eq!(l[0].repo, "o/10");
        assert_eq!(l.len(), CAP);
        assert_eq!(parse(&render(&l)), l);
        // junk entries and a cloud model are dropped
        let text = r#"{"v":1,"sessions":[{"where":"x","repo":"a/b"},{"where":"cloud","repo":"a/b","model":"opus"},{"where":"local"}]}"#;
        assert_eq!(parse(text), [s(None, true, None, "a/b")]);
        assert!(parse("nope").is_empty());
    }

    #[test]
    fn save_is_private() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("st/claude-sessions.json");
        save(&f, &[s(Some("w"), false, Some("opus"), "o/r")]).unwrap();
        assert_eq!(load(&f), [s(Some("w"), false, Some("opus"), "o/r")]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&f).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn local_command() {
        let v = local_argv(
            Path::new("/r/a b"),
            Some(Path::new("/h/.claude-w")),
            Some("opus"),
            "fix 'it'",
        );
        assert_eq!(
            v[4..],
            [
                "/r/a b",
                "env",
                "CLAUDE_CONFIG_DIR=/h/.claude-w",
                "claude",
                "--model",
                "opus",
                "fix 'it'"
            ]
        );
        assert_eq!(
            palette_core::fx::command_string(&v),
            "sh -c 'cd \"$1\" && shift && exec \"$@\"' sh '/r/a b' env CLAUDE_CONFIG_DIR=/h/.claude-w claude --model opus 'fix '\\''it'\\'''"
        );
        assert_eq!(
            local_argv(Path::new("/r"), None, None, "")[4..],
            ["/r", "claude"]
        );
        let h = Path::new("/h");
        assert_eq!(config_env("~/.claude", h), None);
        assert_eq!(config_env("/h/.claude", h), None);
        assert_eq!(config_env("~/.cw", h), Some(PathBuf::from("/h/.cw")));
    }

    #[test]
    fn chrome_command() {
        let has = |names: &'static [&'static str]| move |b: &str| names.contains(&b);
        assert_eq!(
            chrome_argv("https://u", "Profile 1", None, &has(&["chromium"])).unwrap(),
            [
                "sh",
                "-c",
                DETACH,
                "chromium",
                "--profile-directory=Profile 1",
                "https://u"
            ]
        );
        assert_eq!(
            chrome_argv(
                "u",
                "Default",
                None,
                &has(&["google-chrome-stable", "chromium"])
            )
            .unwrap()[3],
            "google-chrome-stable"
        );
        assert_eq!(
            chrome_argv("u", "D", Some("/opt/chrome"), &has(&[])).unwrap()[3],
            "/opt/chrome"
        );
        assert!(chrome_argv("u", "D", None, &has(&[])).is_none());
    }

    /// The host runs it as `bash -c <command_string>` and waits: it must return before a
    /// long-running browser exits, and pass arguments through untouched.
    #[cfg(unix)]
    #[test]
    fn chrome_command_detaches() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("args");
        let bin = t.path().join("fake-chrome");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}.tmp'; mv '{0}.tmp' '{0}'; sleep 5\n",
                out.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let url = "https://x/?a=1&b='$(touch nope)'";
        let argv = chrome_argv(url, "Profile 1", bin.to_str(), &|_| false).unwrap();
        let start = std::time::Instant::now();
        let st = std::process::Command::new("bash")
            .args(["-c", &palette_core::fx::command_string(&argv)])
            .current_dir(t.path())
            .output()
            .unwrap();
        assert!(st.status.success());
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
        for _ in 0..50 {
            if out.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(
            std::fs::read_to_string(&out).unwrap(),
            format!("--profile-directory=Profile 1\n{url}\n")
        );
        assert!(!t.path().join("nope").exists());
    }
}
