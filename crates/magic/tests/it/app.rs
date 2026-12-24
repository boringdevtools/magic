//! `magic app` with a fake Chrome, sudo and desktop.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use tempfile::TempDir;

use crate::common::{code, err, out};
use crate::transcribe::script;

const ID: &str = "hnpfjngllnobngcgfapefoaidbinmjnm";
const LIST: &str = r#"
[[app]]
name = "WhatsApp"
url = "https://web.whatsapp.com/"

[[app]]
name = "Mail"
url = "https://mail.example.com/"
profile = "Work"
"#;

struct W {
    tmp: TempDir,
}

impl W {
    fn new() -> W {
        let w = W {
            tmp: tempfile::tempdir().unwrap(),
        };
        let log = w.p("log").display().to_string();
        script(
            &w.p("bin/google-chrome"),
            &format!("echo \"chrome $*\" >> {log}"),
        );
        script(
            &w.p("bin/sudo"),
            &format!("echo sudo >> {log}; exec \"$@\""),
        );
        w.put("config/magic/apps.toml", LIST);
        w.put(
            "config/google-chrome/Local State",
            r#"{"profile":{"info_cache":{"Profile 1":{"name":"Work"}}}}"#,
        );
        w
    }

    fn p(&self, n: &str) -> PathBuf {
        self.tmp.path().join(n)
    }

    fn put(&self, file: &str, text: &str) {
        fs::create_dir_all(self.p(file).parent().unwrap()).unwrap();
        fs::write(self.p(file), text).unwrap();
    }

    fn install(&self, name: &str, profile: &str) {
        let file = format!("data/applications/chrome-{ID}-{profile}.desktop");
        self.put(&file, &format!("[Desktop Entry]\nName={name}\n"));
    }

    fn log(&self) -> String {
        fs::read_to_string(self.p("log")).unwrap_or_default()
    }

    /// The log once it has `n` lines: Chrome is started without waiting for it.
    fn log_of(&self, n: usize) -> String {
        let end = Instant::now() + Duration::from_secs(10);
        while self.log().lines().count() < n && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.log()
    }

    fn run(&self, env: &[(&str, &str)], args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_magic"))
            .arg("app")
            .args(args)
            .env_clear()
            .env("HOME", self.tmp.path())
            .env("XDG_CONFIG_HOME", self.p("config"))
            .env("XDG_DATA_HOME", self.p("data"))
            .env("XDG_RUNTIME_DIR", self.p("run"))
            .env("MAGIC_APP_POLICY_DIR", self.p("policy"))
            .env("PATH", format!("{}:/usr/bin:/bin", self.p("bin").display()))
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }
}

#[test]
fn sync_writes_the_list_once_and_shows_changes() {
    let w = W::new();
    w.put("policy/mine.json", r#"{"WebAppInstallForceList": []}"#);
    let o = w.run(&[], &["sync"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("+ WhatsApp\n+ Mail\n"), "{}", out(&o));
    assert!(err(&o).contains("mine.json"), "{}", err(&o));
    let file = fs::read_to_string(w.p("policy/magic-apps.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&file).unwrap();
    let list = &v["WebAppInstallForceList"];
    assert_eq!(list[0]["url"], "https://web.whatsapp.com/");
    assert_eq!(list[1]["custom_name"], "Mail");

    assert!(out(&w.run(&[], &["sync"])).contains("already"));
    assert_eq!(w.log(), "sudo\n");

    w.put("config/magic/apps.toml", LIST.split("\n\n").next().unwrap());
    assert!(out(&w.run(&[], &["sync"])).contains("- Mail\n"));
}

#[test]
fn open_starts_the_app_once() {
    let w = W::new();
    // Not installed yet: the page. A second press at once does nothing.
    for _ in 0..2 {
        let o = w.run(&[], &["open", "whats"]);
        assert_eq!(code(&o), 0, "{}", err(&o));
    }
    let page = "chrome --profile-directory=Default --app=https://web.whatsapp.com/\n";
    assert_eq!(w.log_of(1), page);
    // Only the entry of its own profile counts.
    w.install("Mail", "Default");
    w.install("Mail", "Profile_1");
    let o = w.run(&[], &["open", "mail"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let app = format!("{page}chrome --profile-directory=Profile 1 --app-id={ID}\n");
    assert_eq!(w.log_of(2), app);
    let l = out(&w.run(&[], &["list"]));
    assert!(
        l.contains("WhatsApp  not installed") && l.contains("Mail      installed"),
        "{l}"
    );
}

#[test]
fn open_goes_to_the_window() {
    let w = W::new();
    w.install("WhatsApp", "Default");
    let log = w.p("log").display().to_string();
    let class = format!("chrome-{ID}-Default");
    let (sway, hypr, cospace) = (
        [("SWAYSOCK", "x")],
        [("HYPRLAND_INSTANCE_SIGNATURE", "x")],
        [
            ("XDG_CURRENT_DESKTOP", "cospace"),
            ("HYPRLAND_INSTANCE_SIGNATURE", "x"),
        ],
    );
    script(
        &w.p("bin/swaymsg"),
        &format!(
            r#"[ "$1" = -t ] || {{ echo "sway $*" >> {log}; exit; }}
echo '{{"nodes":[{{"id":5,"app_id":"{class}","name":"x","rect":{{}}}}]}}'"#
        ),
    );
    // As with a hyprland.conf: Lua is no dispatcher, and that is no exit code.
    script(
        &w.p("bin/hyprctl"),
        &format!(
            r#"[ "$1" = clients ] && {{ echo '[{{"address":"0xa","class":"{class}","at":[0,0],"size":[1,1]}}]'; exit; }}
case "$2" in hl.*) echo Invalid dispatcher;; *) echo "hypr $*" >> {log}; echo ok;; esac"#
        ),
    );
    script(
        &w.p("bin/cospace"),
        &format!(
            r#"[ "$1" = profile ] && {{ echo '{{"profiles":[{{"active":true,"chrome_directory":"Profile 1"}}]}}'; exit 1; }}
[ "$2" = state ] || {{ echo "cospace $*" >> {log}; exit; }}
echo '{{"command":"ctl","state":{{"windows":[{{"id":9,"app_id":"chrome-web.whatsapp.com__-Profile_1","agent":null}}]}}}}'"#
        ),
    );
    for env in [&sway[..], &hypr, &cospace] {
        let o = w.run(env, &["open", "WhatsApp"]);
        assert_eq!(code(&o), 0, "{}", err(&o));
    }
    assert_eq!(
        w.log(),
        "sway [con_id=5] focus\nhypr dispatch focuswindow address:0xa\ncospace ctl focus-window 9\n"
    );
}

#[test]
fn clear_errors() {
    let w = W::new();
    let o = w.run(&[], &["open", "slack"]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("WhatsApp, Mail"), "{}", err(&o));
    fs::remove_file(w.p("config/magic/apps.toml")).unwrap();
    let o = w.run(&[], &["sync"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("[[app]]"), "{}", err(&o));
}
