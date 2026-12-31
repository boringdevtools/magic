//! `magic record` and `magic shot text` against fake wf-recorder, slurp, grim, tesseract, zbarimg and wl-copy.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use tempfile::TempDir;

use crate::common::{code, err, out};
use crate::transcribe::script;

struct W(TempDir);

impl W {
    fn new() -> W {
        let w = W(tempfile::tempdir().unwrap());
        for d in ["home", "run"] {
            fs::create_dir(w.at(d)).unwrap();
        }
        w.tool(
            "wf-recorder",
            "echo \"$@\" >> $T/rec.log\nfor a; do f=\"$a\"; done\n\
             trap 'echo video > \"$f\"; exit 0' INT\nwhile :; do sleep 0.05; done",
        );
        w.tool("slurp", "echo '10,20 300x200'");
        w.tool("wl-copy", "echo \"$2\" > $T/type; cat > $T/copy");
        w.tool("notify-send", "echo \"$@\" >> $T/notify");
        w.tool(
            "pactl",
            "case $1 in get-default-sink) echo spk;; *) echo headset;; esac",
        );
        w.tool(
            "ffmpeg",
            "case \"$*\" in *-encoders*) echo ' V libx264 x';;\n\
             *.gif) for a; do f=\"$a\"; done; echo gif > \"$f\";; *) exit 1;; esac",
        );
        w.tool(
            "grim",
            "for a; do f=\"$a\"; done; echo \"$@\" > $T/grim; echo png > \"$f\"",
        );
        w
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.at(name)).unwrap_or_default()
    }

    fn tool(&self, name: &str, body: &str) {
        script(&self.at("bin").join(name), body);
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_magic"))
            .args(args)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.at("bin").display()),
            )
            .env("HOME", self.at("home"))
            .env("XDG_RUNTIME_DIR", self.at("run"))
            .env("T", self.0.path())
            .output()
            .unwrap()
    }

    fn videos(&self) -> Vec<String> {
        let dir = fs::read_dir(self.at("home/Videos/Recordings"));
        let mut all: Vec<String> = dir
            .into_iter()
            .flatten()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }
}

#[test]
fn the_same_command_starts_and_stops() {
    let w = W::new();
    let r = w.run(&["record", "--sound", "system"]);
    assert_eq!(code(&r), 0, "{}", err(&r));
    let status = out(&w.run(&["record", "status", "--json"]));
    assert!(status.contains("\"state\":\"recording\""), "{status}");
    let r = w.run(&["record"]);
    assert_eq!(code(&r), 0, "{}", err(&r));
    let video = out(&r).trim().to_owned();
    assert_eq!(fs::read_to_string(&video).unwrap(), "video\n");
    assert!(video.ends_with(".mp4"));
    let log = w.read("rec.log");
    assert!(log.starts_with("-g 10,20 300x200 -c libx264 "), "{log}");
    assert!(log.contains(" --audio=spk.monitor -f "), "{log}");
    assert_eq!(w.read("type"), "text/uri-list\n");
    assert_eq!(w.read("copy"), format!("file://{video}\r\n"));
    assert!(w.read("notify").contains("copied, saved"));
    assert_eq!(out(&w.run(&["record", "status"])), "idle\n");
    assert_eq!(code(&w.run(&["record", "stop"])), 3);
}

#[test]
fn a_gif_replaces_the_video_and_cancel_leaves_nothing() {
    let w = W::new();
    assert_eq!(code(&w.run(&["record", "--gif"])), 0);
    let r = w.run(&["record", "stop"]);
    assert!(out(&r).trim().ends_with(".gif"), "{}", err(&r));
    assert_eq!(w.videos().len(), 1);
    assert_eq!(code(&w.run(&["record"])), 0);
    assert_eq!(code(&w.run(&["record", "cancel"])), 0);
    assert_eq!(w.videos().len(), 1, "{:?}", w.videos());
    assert_eq!(w.read("rec.log").lines().count(), 2);
}

#[test]
fn what_goes_wrong_is_said() {
    let w = W::new();
    w.tool("slurp", "echo 'selection cancelled' >&2; exit 1");
    assert_eq!(code(&w.run(&["record"])), 3);
    w.tool("slurp", "echo '10,20 300x200'");
    w.tool("wf-recorder", "echo 'no such codec' >&2; exit 1");
    let r = w.run(&["record"]);
    assert_eq!(code(&r), 1);
    assert!(err(&r).contains("no such codec"), "{}", err(&r));
    assert!(w.read("notify").contains("no such codec"));
    assert_eq!(out(&w.run(&["record", "status"])), "idle\n");
}

#[test]
fn text_and_codes_are_copied() {
    let w = W::new();
    w.tool("zbarimg", "exit 4");
    w.tool(
        "tesseract",
        "case $1 in --list-langs) printf 'List\\ndeu\\neng\\nosd\\n';;\n\
         *) echo \"$@\" > $T/tess; cat > /dev/null; printf '  Grüße\\n\\n\\f';; esac",
    );
    let r = w.run(&["shot", "text"]);
    assert_eq!(
        (code(&r), out(&r).as_str()),
        (0, "  Grüße\n"),
        "{}",
        err(&r)
    );
    assert_eq!(w.read("copy"), "  Grüße");
    assert_eq!(w.read("tess"), "- - --psm 6 -l deu+eng\n");
    assert!(w.read("grim").starts_with("-g 10,20 300x200 "));
    w.tool("zbarimg", "echo https://example.com/a");
    assert_eq!(out(&w.run(&["shot", "text"])), "https://example.com/a\n");
    w.tool("zbarimg", "exit 4");
    w.tool("tesseract", "exit 0");
    let r = w.run(&["shot", "text"]);
    assert_eq!(code(&r), 1);
    assert!(err(&r).contains("nothing to read"), "{}", err(&r));
}
