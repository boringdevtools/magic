//! `magic monitors` against a fake `hyprctl` that keeps its monitors in a file.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

use crate::common::{code, err, out};
use crate::transcribe::script;

const LAPTOP: &str = r#"{"id":0,"name":"eDP-1","make":"BOE","model":"NE135","serial":"","width":1920,"height":1200,"refreshRate":60.0,"x":X,"y":0,"scale":1.0,"transform":0,"disabled":OFF,"mirrorOf":"none","availableModes":["1920x1200@60.00Hz"]}"#;
const DELL: &str = r#"{"id":1,"name":"DP-3","make":"Dell","model":"U27","serial":"A1","width":2560,"height":1440,"refreshRate":59.951,"x":X,"y":0,"scale":1.0,"transform":0,"disabled":OFF,"mirrorOf":"none","availableModes":["2560x1440@59.95Hz"]}"#;

fn mon(m: &str, x: i32, off: bool) -> String {
    m.replace("\"x\":X", &format!("\"x\":{x}"))
        .replace("OFF", &off.to_string())
}

struct W {
    tmp: TempDir,
}

impl W {
    /// Each `eval` or batch turns `next` into the state, as if Hyprland had done it.
    fn new() -> W {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path().display().to_string();
        script(
            &tmp.path().join("bin/hyprctl"),
            &format!(
                r#"case "$1" in
monitors) cat {t}/state;;
eval) [ -e {t}/legacy ] && {{ echo "eval is only supported with the lua config manager"; exit 0; }}
  echo "$2" >> {t}/log; [ -e {t}/next ] && mv {t}/next {t}/state; echo ok;;
--batch) echo "$2" >> {t}/log; [ -e {t}/next ] && mv {t}/next {t}/state; printf 'ok\n\nok\n';;
reload) echo reload >> {t}/log; echo ok;;
esac"#
            ),
        );
        W { tmp }
    }

    fn p(&self, n: &str) -> PathBuf {
        self.tmp.path().join(n)
    }

    fn put(&self, file: &str, ms: &[String]) {
        let tmp = self.p("tmp");
        fs::write(&tmp, format!("[{}]", ms.join(","))).unwrap();
        fs::rename(tmp, self.p(file)).unwrap();
    }

    fn log(&self) -> String {
        fs::read_to_string(self.p("log")).unwrap_or_default()
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let bin: &Path = &self.p("bin");
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.arg("monitors")
            .args(args)
            .env_clear()
            .env("HOME", self.tmp.path())
            .env("XDG_STATE_HOME", self.p("state-home"))
            .env("XDG_RUNTIME_DIR", self.tmp.path())
            .env("HYPRLAND_INSTANCE_SIGNATURE", "test")
            .env("MAGIC_MON_POLL", "1")
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }
}

#[test]
fn external_is_applied_and_remembered() {
    let w = W::new();
    w.put("state", &[mon(LAPTOP, 2560, false), mon(DELL, 0, false)]);
    w.put("next", &[mon(LAPTOP, 2560, true), mon(DELL, 0, false)]);
    let o = w.run(&["external"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let log = w.log();
    assert!(
        log.contains("output = \"DP-3\", disabled = false, mode = \"2560x1440@59.95\""),
        "{log}"
    );
    assert!(log.contains("output = \"eDP-1\", disabled = true"), "{log}");
    assert!(out(&o).contains("Laptop screen  eDP-1  off"), "{}", out(&o));

    // The desktop read its config again: `auto` undoes that.
    w.put("state", &[mon(LAPTOP, 2560, false), mon(DELL, 0, false)]);
    w.put("next", &[mon(LAPTOP, 2560, true), mon(DELL, 0, false)]);
    let o = w.run(&["auto"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(w.log().lines().count(), 2);
    assert!(out(&w.run(&["auto"])).contains("already as remembered"));
    let s = w.run(&["status", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out(&s)).unwrap();
    assert_eq!(v["remembered"], true);
}

#[test]
fn a_hyprland_conf_gets_keywords() {
    let w = W::new();
    fs::write(w.p("legacy"), "").unwrap();
    w.put("state", &[mon(LAPTOP, 2560, false), mon(DELL, 0, false)]);
    w.put("next", &[mon(LAPTOP, 0, false), mon(DELL, 1920, false)]);
    let o = w.run(&["extend", "right"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        w.log(),
        "keyword monitor eDP-1,1920x1200@60.00,0x0,1,transform,0 ; keyword monitor DP-3,2560x1440@59.95,1920x0,1,transform,0\n"
    );
}

#[test]
fn never_dark_and_clear_errors() {
    let w = W::new();
    w.put("state", &[mon(LAPTOP, 0, false)]);
    let o = w.run(&["off", "laptop"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("last monitor"), "{}", err(&o));
    let o = w.run(&["external"]);
    assert!(err(&o).contains("only one monitor"), "{}", err(&o));
    let o = w.run(&["on", "samsung"]);
    assert_eq!(code(&o), 2);
    let o = w.run(&["mode", "eDP-1", "800x600"]);
    assert_eq!(code(&o), 2);
    assert_eq!(w.log(), "");
    // Said yes, did nothing.
    w.put("state", &[mon(LAPTOP, 0, false), mon(DELL, 1920, true)]);
    let o = w.run(&["on", "dell"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("DP-3 did not turn on"), "{}", err(&o));
}

#[test]
fn alignment_is_applied_and_kept() {
    let w = W::new();
    let laptop = |y: i32| mon(LAPTOP, 2560, false).replace("\"y\":0", &format!("\"y\":{y}"));
    w.put("state", &[laptop(0), mon(DELL, 0, false)]);
    w.put("next", &[laptop(200), mon(DELL, 0, false)]);
    let o = w.run(&["align", "bottom", "40"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(w.log().contains("position = \"2560x200\""), "{}", w.log());
    assert!(
        out(&o).contains("lined up at the bottom, 40 px lower than the laptop"),
        "{}",
        out(&o)
    );
    assert!(err(&o).contains("mon install"), "{}", err(&o));
    let o = w.run(&["align"]);
    assert!(out(&o).contains("at the bottom, 40 px"), "{}", out(&o));

    // The desktop put them back at one height.
    w.put("state", &[laptop(0), mon(DELL, 0, false)]);
    w.put("next", &[laptop(200), mon(DELL, 0, false)]);
    assert_eq!(code(&w.run(&["auto"])), 0);
    assert_eq!(w.log().lines().count(), 2, "{}", w.log());

    // Moved by hand: that counts from now on.
    w.put("state", &[laptop(5), mon(DELL, 0, false)]);
    assert_eq!(code(&w.run(&["save"])), 0);
    assert!(out(&w.run(&["auto"])).contains("already as remembered"));

    w.put("state", &[laptop(0), mon(DELL, 0, true)]);
    let o = w.run(&["align", "center", "-10"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("no two monitors"), "{}", err(&o));
}

/// Only the monitor was on and is unplugged: the laptop must come back by itself.
#[test]
fn watch_turns_the_laptop_on_after_unplugging() {
    let w = W::new();
    w.put("state", &[mon(LAPTOP, 0, false), mon(DELL, 1920, false)]);
    w.put("next", &[mon(LAPTOP, 0, true), mon(DELL, 0, false)]);
    assert_eq!(code(&w.run(&["external"])), 0);
    let mut c = w
        .cmd(&["watch"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    w.put("next", &[mon(LAPTOP, 0, false)]);
    w.put("state", &[mon(LAPTOP, 0, true)]);
    let end = Instant::now() + Duration::from_secs(10);
    let on = || {
        fs::read_to_string(w.p("state"))
            .unwrap()
            .contains("\"disabled\":false")
    };
    while !on() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    c.kill().unwrap();
    c.wait().unwrap();
    assert!(on(), "{}", w.log());
}
