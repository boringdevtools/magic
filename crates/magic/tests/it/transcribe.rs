//! `magic transcribe` against fake recorder, whisper-cli, wl-copy, wtype and notify-send.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

use crate::common::{code, err, out};

struct W {
    tmp: TempDir,
}

pub fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

impl W {
    fn new() -> W {
        let w = W {
            tmp: tempfile::tempdir().unwrap(),
        };
        let t = w.tmp.path();
        for d in ["home", "config", "run"] {
            fs::create_dir_all(t.join(d)).unwrap();
        }
        fs::set_permissions(t.join("run"), fs::Permissions::from_mode(0o700)).unwrap();
        let bin = t.join("bin");
        let log = |n: &str| t.join(n).display().to_string();
        script(
            &bin.join("parecord"),
            &format!(
                "echo \"$@\" >> {}\nfor a; do w=\"$a\"; done\necho audio > \"$w\"\nexec sleep 30",
                log("rec.log")
            ),
        );
        script(&bin.join("wl-copy"), &format!("cat > {}", log("copy.log")));
        script(
            &bin.join("wtype"),
            &format!("echo \"$@\" > {}", log("type.log")),
        );
        script(
            &bin.join("notify-send"),
            &format!("echo \"$@\" >> {}", log("notify.log")),
        );
        let wd = t.join("whisper");
        fs::create_dir_all(wd.join("models")).unwrap();
        fs::write(wd.join("models/ggml-base.en.bin"), b"m").unwrap();
        script(
            &wd.join("build/bin/whisper-cli"),
            &format!(
                "echo \"$@\" > {}\ncat {}",
                log("whisper.log"),
                log("whisper.out")
            ),
        );
        fs::write(
            t.join("whisper.out"),
            "whisper_init: WARNING: x\n[00:00 --> 00:02]\n  hello    big\n world \n",
        )
        .unwrap();
        w.config(&format!("whisper_dir = {:?}\n", wd.display().to_string()));
        w
    }

    fn config(&self, text: &str) {
        let d = self.tmp.path().join("config/magic");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("transcribe.toml"), text).unwrap();
    }

    fn p(&self, n: &str) -> PathBuf {
        self.tmp.path().join(n)
    }

    fn read(&self, n: &str) -> String {
        fs::read_to_string(self.p(n)).unwrap_or_default()
    }

    fn run(&self, args: &[&str]) -> Output {
        let t = self.tmp.path();
        Command::new(env!("CARGO_BIN_EXE_magic"))
            .arg("transcribe")
            .args(args)
            .env_clear()
            .env("HOME", t.join("home"))
            .env("XDG_CONFIG_HOME", t.join("config"))
            .env("XDG_RUNTIME_DIR", t.join("run"))
            .env("PATH", format!("{}:/usr/bin:/bin", t.join("bin").display()))
            .output()
            .unwrap()
    }

    fn status(&self) -> serde_json::Value {
        let o = self.run(&["status", "--json"]);
        assert_eq!(code(&o), 0, "{}", err(&o));
        serde_json::from_str(out(&o).trim()).unwrap()
    }
}

#[test]
fn start_status_stop_types_and_copies() {
    let w = W::new();
    let s = w.status();
    assert_eq!(s["state"], "idle");
    assert_eq!(s["ready"], true, "{s}");
    assert!(s["problem"].is_null());
    assert!(
        s["model"]
            .as_str()
            .unwrap()
            .ends_with("whisper/models/ggml-base.en.bin")
    );

    let o = w.run(&["start", "--no-notify"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        w.read("rec.log")
            .contains("--channels=1 --rate=16000 --format=s16le")
    );
    let s = w.status();
    assert_eq!(s["state"], "recording");
    assert!(s["since"].as_u64().unwrap() > 0);
    // Starting again is an error.
    assert_eq!(code(&w.run(&["start", "--no-notify"])), 1);

    let o = w.run(&["stop", "--json", "--notify"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(out(&o).trim()).unwrap();
    assert_eq!(v["text"], "hello big world");
    assert_eq!(
        (v["typed"].as_bool(), v["copied"].as_bool()),
        (Some(true), Some(true))
    );
    assert_eq!(w.read("copy.log"), "hello big world");
    assert_eq!(w.read("type.log").trim(), "-d 5 -s 50 -- hello big world");
    let n = w.read("notify.log");
    assert!(
        n.contains("x-dunst-stack-tag:whisper-recording") && n.contains("Transcribing…"),
        "{n}"
    );
    let wl = w.read("whisper.log");
    assert!(
        wl.contains("-m ") && wl.contains("-nt") && !wl.contains("-l "),
        "{wl}"
    );
    assert_eq!(w.status()["state"], "idle");
    assert!(!w.p("run/magic/transcribe/recording.wav").exists());
}

#[test]
fn stop_plain_prints_text_and_flags_skip_tools() {
    let w = W::new();
    w.config(&format!(
        "whisper_dir = {:?}\nlanguage = \"de\"\nthreads = 3\n",
        w.p("whisper").display().to_string()
    ));
    assert_eq!(code(&w.run(&["start", "--no-notify"])), 0);
    let o = w.run(&["stop", "--no-type", "--no-notify"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "hello big world\n");
    assert_eq!(w.read("type.log"), "");
    assert_eq!(w.read("copy.log"), "hello big world");
    assert!(w.read("whisper.log").contains("-l de -t 3"));

    assert_eq!(code(&w.run(&["start", "--no-notify"])), 0);
    let o = w.run(&["stop", "--json", "--no-copy", "--no-type", "--no-notify"]);
    let v: serde_json::Value = serde_json::from_str(out(&o).trim()).unwrap();
    assert_eq!(
        (v["typed"].as_bool(), v["copied"].as_bool()),
        (Some(false), Some(false))
    );
}

#[test]
fn toggle_starts_then_stops() {
    let w = W::new();
    assert_eq!(code(&w.run(&["--no-notify"])), 0);
    assert_eq!(w.status()["state"], "recording");
    let o = w.run(&["toggle", "--no-notify"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "hello big world\n");
    assert_eq!(w.status()["state"], "idle");
}

#[test]
fn cancel_discards_audio_and_nothing_to_stop_is_3() {
    let w = W::new();
    assert_eq!(code(&w.run(&["stop", "--no-notify"])), 3);
    assert_eq!(code(&w.run(&["cancel", "--no-notify"])), 3);
    assert_eq!(code(&w.run(&["start", "--no-notify"])), 0);
    let o = w.run(&["cancel", "--no-notify"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(w.status()["state"], "idle");
    assert_eq!(w.read("whisper.log"), "");
    assert_eq!(code(&w.run(&["stop", "--no-notify"])), 3);
}

#[test]
fn stale_pid_is_idle() {
    let w = W::new();
    assert_eq!(code(&w.run(&["start", "--no-notify"])), 0);
    let pid: i32 = fs::read_to_string(w.p("run/magic/transcribe/pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    Command::new("kill").arg(pid.to_string()).status().unwrap();
    for _ in 0..50 {
        if w.status()["state"] == "idle" {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("never idle");
}

#[test]
fn no_speech_is_exit_3() {
    let w = W::new();
    fs::write(w.p("whisper.out"), "[BLANK_AUDIO]\n").unwrap();
    assert_eq!(code(&w.run(&["start", "--no-notify"])), 0);
    let o = w.run(&["stop", "--notify"]);
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert_eq!(out(&o), "");
    assert!(w.read("notify.log").contains("No speech detected"));
    assert_eq!(w.read("copy.log"), "");
    assert_eq!(w.read("type.log"), "");
    assert_eq!(w.status()["state"], "idle");
}

#[test]
fn not_ready_when_pieces_are_missing() {
    let w = W::new();
    w.config("whisper_dir = \"/nonexistent\"\n");
    let s = w.status();
    assert_eq!(s["ready"], false);
    assert!(s["problem"].as_str().unwrap().contains("whisper-cli"));
    let o = w.run(&["start", "--no-notify"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("whisper-cli"), "{}", err(&o));

    let w = W::new();
    fs::remove_file(w.p("whisper/models/ggml-base.en.bin")).unwrap();
    assert!(w.status()["problem"].as_str().unwrap().contains("model"));

    let w = W::new();
    fs::remove_file(w.p("bin/parecord")).unwrap();
    let s = w.status();
    assert_eq!(s["ready"], false);
    assert!(s["problem"].as_str().unwrap().contains("recorder"), "{s}");
}

#[test]
fn pw_record_fallback_and_usage() {
    let w = W::new();
    fs::remove_file(w.p("bin/parecord")).unwrap();
    let log = w.p("rec.log").display().to_string();
    script(
        &w.p("bin/pw-record"),
        &format!("echo \"$@\" >> {log}\nfor a; do w=\"$a\"; done\necho a > \"$w\"\nexec sleep 30"),
    );
    assert_eq!(code(&w.run(&["start", "--no-notify"])), 0);
    assert!(
        w.read("rec.log")
            .contains("--rate 16000 --channels 1 --format s16")
    );
    assert_eq!(code(&w.run(&["cancel", "--no-notify"])), 0);
    assert_eq!(code(&w.run(&["bogus"])), 2);
}

#[test]
fn config_init_never_overwrites() {
    let w = W::new();
    let o = w.run(&["config", "--init"]);
    assert_ne!(code(&o), 0);
    fs::remove_file(w.p("config/magic/transcribe.toml")).unwrap();
    let o = w.run(&["config", "--init"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        w.read("config/magic/transcribe.toml")
            .contains("whisper_dir")
    );
}
