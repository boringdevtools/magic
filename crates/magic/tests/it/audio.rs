//! `magic audio` against a fake `pactl`.

use std::fs;
use std::process::{Command, Output};

use tempfile::TempDir;

use crate::common::{code, err, out};
use crate::transcribe::script;

struct W {
    tmp: TempDir,
}

impl W {
    fn new() -> W {
        let tmp = tempfile::tempdir().unwrap();
        let t = tmp.path().display().to_string();
        let dev = |i: u32, name: &str, label: &str| {
            format!(
                r#"{{"index":{i},"name":"{name}","description":"{label}","mute":false,"volume":{{"l":{{"value_percent":"50%"}}}},"properties":{{}},"ports":[],"active_port":null}}"#
            )
        };
        let put = |n: &str, v: &[String]| {
            fs::write(tmp.path().join(n), format!("[{}]", v.join(","))).unwrap();
        };
        put(
            "sinks",
            &[
                dev(1, "alsa_output.pci-1.analog", "Speakers"),
                dev(2, "bluez_output.AA_BB.1", "Buds"),
            ],
        );
        put(
            "sources",
            &[
                dev(1, "alsa_output.pci-1.analog.monitor", "Monitor of Speakers"),
                dev(3, "alsa_input.pci-1.mic", "Laptop mic"),
                dev(4, "bluez_input.AA_BB", "Buds mic"),
            ],
        );
        put(
            "sink-inputs",
            &[
                r#"{"index":70,"sink":1,"properties":{}}"#.into(),
                r#"{"index":71,"sink":1,"properties":{"node.link-group":"effects"}}"#.into(),
            ],
        );
        put(
            "source-outputs",
            &[
                r#"{"index":80,"source":3,"properties":{}}"#.into(),
                r#"{"index":81,"source":1,"properties":{}}"#.into(),
            ],
        );
        put(
            "cards",
            &[r#"{"name":"bluez_card.AA_BB","active_profile":"a2dp-sink","properties":{"device.description":"Buds"},"profiles":{"a2dp-sink":{"sinks":1,"sources":0,"priority":9,"available":true},"headset-head-unit":{"sinks":1,"sources":1,"priority":3,"available":true}}}"#.into()],
        );
        fs::write(tmp.path().join("sink"), "alsa_output.pci-1.analog").unwrap();
        fs::write(tmp.path().join("source"), "alsa_input.pci-1.mic").unwrap();
        script(
            &tmp.path().join("bin/pactl"),
            &format!(
                r#"case "$*" in
"-f json info") printf '{{"default_sink_name":"%s","default_source_name":"%s"}}' "$(cat {t}/sink)" "$(cat {t}/source)"; exit;;
"-f json list "*) cat "{t}/$4"; exit;;
esac
echo "$*" >> {t}/log
case "$1" in
set-default-sink) printf %s "$2" > {t}/sink;;
set-default-source) printf %s "$2" > {t}/source;;
esac"#
            ),
        );
        W { tmp }
    }

    fn log(&self) -> String {
        fs::read_to_string(self.tmp.path().join("log")).unwrap_or_default()
    }

    fn ranks(&self) -> serde_json::Value {
        let f = self.tmp.path().join("state/magic/audio.json");
        serde_json::from_str(&fs::read_to_string(f).unwrap()).unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        let t = self.tmp.path();
        Command::new(env!("CARGO_BIN_EXE_magic"))
            .arg("audio")
            .args(args)
            .env_clear()
            .env("HOME", t)
            .env("XDG_STATE_HOME", t.join("state"))
            .env("PATH", format!("{}:/usr/bin:/bin", t.join("bin").display()))
            .output()
            .unwrap()
    }
}

/// The default first: a stream moved before that stays tied to the device.
#[test]
fn out_sets_the_default_then_moves_the_streams() {
    let w = W::new();
    let o = w.run(&["out", "buds"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        w.log(),
        "set-default-sink bluez_output.AA_BB.1\nmove-sink-input 70 bluez_output.AA_BB.1\n"
    );
    assert_eq!(
        w.ranks()["outputs"],
        serde_json::json!(["bluez_output.AA_BB", "alsa_output.pci-1.analog"])
    );
    assert!(out(&w.run(&[])).contains("● Buds  50%"));
}

#[test]
fn in_leaves_a_screen_recorder_alone() {
    let w = W::new();
    let o = w.run(&["in", "buds"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        w.log(),
        "set-default-source bluez_input.AA_BB\nmove-source-output 80 bluez_input.AA_BB\n"
    );
    let o = w.run(&["in", "speakers"]);
    assert_eq!(code(&o), 2, "the monitor of an output is no microphone");
}

#[test]
fn call_switches_the_headset_and_back() {
    let w = W::new();
    let o = w.run(&["call", "on"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let log = w.log();
    assert!(
        log.starts_with("set-card-profile bluez_card.AA_BB headset-head-unit\nset-default-sink bluez_output.AA_BB.1\n"),
        "{log}"
    );
    assert!(
        log.contains("set-default-source bluez_input.AA_BB\n"),
        "{log}"
    );
    let o = w.run(&["call", "off"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let log = w.log();
    let mic = log.rfind("set-default-source alsa_input.pci-1.mic");
    assert!(mic.unwrap() < log.rfind("a2dp-sink").unwrap(), "{log}");
    assert_eq!(w.ranks()["inputs"][0], "alsa_input.pci-1.mic");
}

#[test]
fn connect_uses_the_headset_for_a_call_and_again_disconnects() {
    let w = W::new();
    let t = w.tmp.path().display().to_string();
    script(
        &w.tmp.path().join("bin/bluetoothctl"),
        &format!(
            r#"echo "bt $*" >> {t}/log
case "$*" in
"devices Paired") echo "Device AA:BB:CC:DD:EE:FF My Buds"; echo "Device AA:BB:CC:DD:EE:00 Mouse";;
"info AA:BB:CC:DD:EE:00") echo "	Icon: input-mouse";;
info*) echo "	Icon: audio-headset"; echo "	Connected: $(cat {t}/on 2>/dev/null || echo no)";;
*" connect "*) [ -e {t}/away ] && echo "Failed to connect: br-connection-page-timeout" || echo yes > {t}/on;;
disconnect*) rm {t}/on;;
esac"#
        ),
    );
    script(
        &w.tmp.path().join("bin/notify-send"),
        &format!("echo \"say $*\" >> {t}/log"),
    );
    // The sound server names it after the address.
    for f in ["cards", "sinks", "sources"] {
        let f = w.tmp.path().join(f);
        let text = fs::read_to_string(&f).unwrap();
        fs::write(f, text.replace("AA_BB", "AA_BB_CC_DD_EE_FF")).unwrap();
    }
    fs::write(w.tmp.path().join("away"), "").unwrap();
    let o = w.run(&["connect"]);
    assert_eq!(code(&o), 1);
    assert!(w.log().contains("say magic audio My Buds does not answer"));
    fs::remove_file(w.tmp.path().join("away")).unwrap();

    let o = w.run(&["connect", "buds"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let log = w.log();
    for want in [
        "bt --timeout 10 connect AA:BB:CC:DD:EE:FF\n",
        "set-card-profile bluez_card.AA_BB_CC_DD_EE_FF headset-head-unit\n",
        "set-default-sink bluez_output.AA_BB_CC_DD_EE_FF.1\n",
        "set-default-source bluez_input.AA_BB_CC_DD_EE_FF\n",
        "say magic audio Buds: call",
    ] {
        assert!(log.contains(want), "{want} in {log}");
    }
    let o = w.run(&["connect"]);
    assert_eq!(out(&o), "My Buds disconnected\n", "{}", err(&o));
}

#[test]
fn volume_mute_and_next() {
    let w = W::new();
    assert_eq!(out(&w.run(&["vol", "+5"])), "Speakers 55%\n");
    assert_eq!(out(&w.run(&["vol", "-5", "--mic"])), "Laptop mic 45%\n");
    assert_eq!(out(&w.run(&["mute"])), "Speakers muted\n");
    assert_eq!(out(&w.run(&["next"])), "Buds\n");
    assert_eq!(code(&w.run(&["vol", "loud"])), 2);
}
