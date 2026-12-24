//! Reading and changing sound devices with `pactl` (PipeWire and PulseAudio).

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::Value;
use std::process::Command;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Bluetooth,
    Usb,
    Hdmi,
    Internal,
    /// Effects, loopbacks, network.
    #[default]
    Virtual,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Device {
    /// Stays the same when a Bluetooth headset changes its profile; `name` may not.
    pub id: String,
    pub name: String,
    pub label: String,
    pub kind: Kind,
    /// In percent.
    pub volume: u32,
    pub muted: bool,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Out,
    In,
}

impl Dir {
    fn device(self) -> &'static str {
        match self {
            Dir::Out => "sink",
            Dir::In => "source",
        }
    }
    fn stream(self) -> &'static str {
        match self {
            Dir::Out => "sink-input",
            Dir::In => "source-output",
        }
    }
}

/// A Bluetooth headset and its two ways to work.
#[derive(Clone, Debug, PartialEq)]
pub struct Headset {
    pub card: String,
    pub id: String,
    pub label: String,
    pub profile: String,
    /// Good sound, no microphone.
    pub music: Option<String>,
    pub call: Option<String>,
}

impl Headset {
    pub fn in_call(&self) -> bool {
        self.call.is_some() && self.profile.starts_with("headset")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub outputs: Vec<Device>,
    pub inputs: Vec<Device>,
}

impl Snapshot {
    pub fn of(&self, d: Dir) -> &[Device] {
        match d {
            Dir::Out => &self.outputs,
            Dir::In => &self.inputs,
        }
    }
}

pub fn pactl(args: &[&str]) -> Result<String> {
    // A fixed locale: pactl writes numbers and event lines in the user's language.
    let o = Command::new("pactl")
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .output();
    let o = match o {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("`pactl` is not installed (Fedora: sudo dnf install pulseaudio-utils)")
        }
        o => o.context("run pactl")?,
    };
    if !o.status.success() {
        bail!(
            "pactl {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

pub fn list(what: &str) -> Result<Vec<Value>> {
    let t = pactl(&["-f", "json", "list", what])?;
    if t.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&t).with_context(|| format!("read `pactl list {what}`"))
}

pub fn snapshot() -> Result<Snapshot> {
    let info: Value =
        serde_json::from_str(&pactl(&["-f", "json", "info"])?).context("read `pactl info`")?;
    let def = |k: &str| info[k].as_str().unwrap_or_default().to_string();
    Ok(Snapshot {
        outputs: devices(&list("sinks")?, &def("default_sink_name")),
        inputs: devices(&list("sources")?, &def("default_source_name")),
    })
}

fn prop<'a>(v: &'a Value, k: &str) -> &'a str {
    v["properties"][k].as_str().unwrap_or_default()
}

/// `bluez_output.AA_BB.1` and `bluez_output.AA_BB.headset-head-unit` are one device.
fn stable_id(name: &str) -> String {
    if name.starts_with("bluez_") {
        name.split('.').take(2).collect::<Vec<_>>().join(".")
    } else {
        name.to_string()
    }
}

fn kind(v: &Value, name: &str, port_type: &str) -> Kind {
    let l = name.to_lowercase();
    let port = port_type.to_lowercase();
    if l.starts_with("bluez") || prop(v, "device.bus") == "bluetooth" {
        Kind::Bluetooth
    } else if l.contains("hdmi") || l.contains("displayport") || port.contains("hdmi") {
        Kind::Hdmi
    } else if prop(v, "device.bus") == "usb" || l.contains(".usb-") {
        Kind::Usb
    } else if l.starts_with("alsa_") {
        Kind::Internal
    } else {
        Kind::Virtual
    }
}

fn is_monitor(v: &Value) -> bool {
    prop(v, "device.class") == "monitor"
        || v["name"].as_str().is_some_and(|n| n.ends_with(".monitor"))
}

/// The devices one can hear or speak into now: no monitors of outputs, no empty sockets.
pub fn devices(list: &[Value], default: &str) -> Vec<Device> {
    let mut out: Vec<Device> = list
        .iter()
        .filter(|v| !is_monitor(v))
        .filter_map(|v| {
            let name = v["name"].as_str()?;
            let active_port = v["active_port"].as_str().unwrap_or_default();
            let ports = v["ports"].as_array();
            let port = ports
                .into_iter()
                .flatten()
                .find(|p| p["name"].as_str() == Some(active_port));
            let absent = port.is_some_and(|p| p["availability"].as_str() == Some("not available"));
            // `auto_null` stands in when there is no device at all.
            if name == "auto_null" || (absent && name != default) {
                return None;
            }
            let port_type = port.and_then(|p| p["type"].as_str()).unwrap_or_default();
            let kind = kind(v, name, port_type);
            let mut label = v["description"].as_str().unwrap_or(name).to_string();
            // One card for speakers and headphones: say which of them is on.
            if let Some(p) = port.and_then(|p| p["description"].as_str())
                && kind == Kind::Internal
                && !label.to_lowercase().contains(&p.to_lowercase())
            {
                label = format!("{label} ({p})");
            }
            let volume = v["volume"]
                .as_object()
                .into_iter()
                .flat_map(|o| o.values())
                .filter_map(|c| {
                    let t = c["value_percent"].as_str()?;
                    t.trim_end_matches('%').trim().parse::<u32>().ok()
                })
                .max();
            Some(Device {
                id: stable_id(name),
                name: name.into(),
                label,
                kind,
                volume: volume.unwrap_or(0),
                muted: v["mute"].as_bool() == Some(true),
                active: name == default,
            })
        })
        .collect();
    // Two devices of one kind: the end of the name tells them apart.
    let labels: Vec<String> = out.iter().map(|d| d.label.clone()).collect();
    for d in &mut out {
        if labels.iter().filter(|l| **l == d.label).count() > 1 {
            d.label = format!("{} [{}]", d.label, d.name.rsplit('.').next().unwrap_or(""));
        }
    }
    out
}

pub fn headsets(cards: &[Value]) -> Vec<Headset> {
    cards
        .iter()
        .filter_map(|c| {
            let name = c["name"].as_str()?;
            let mac = name.strip_prefix("bluez_card.")?;
            let num = |p: &Value, k: &str| p[k].as_i64().unwrap_or(0);
            let best = |mic: bool| {
                c["profiles"]
                    .as_object()?
                    .iter()
                    .filter(|(_, p)| p["available"].as_bool() != Some(false))
                    .filter(|(_, p)| num(p, "sinks") > 0 && (num(p, "sources") > 0) == mic)
                    .filter(|(n, _)| n.starts_with("headset") == mic)
                    .max_by_key(|(_, p)| num(p, "priority"))
                    .map(|(n, _)| n.clone())
            };
            let label = [prop(c, "device.description"), prop(c, "device.alias"), mac];
            Some(Headset {
                card: name.into(),
                id: mac.into(),
                label: label.into_iter().find(|l| !l.is_empty())?.into(),
                profile: c["active_profile"].as_str().unwrap_or_default().into(),
                music: best(false),
                call: best(true),
            })
        })
        .collect()
}

/// Makes `d` the default and brings the running streams over.
///
/// The order matters: a stream moved to a device that is not the default stays tied to it for
/// good, one moved to the default follows the default from then on.
pub fn use_device(dir: Dir, d: &Device) -> Result<()> {
    pactl(&[&format!("set-default-{}", dir.device()), &d.name])?;
    // Who records what is heard (a screen recorder) does so on purpose.
    let monitors: Vec<u64> = match dir {
        Dir::Out => Vec::new(),
        Dir::In => list("sources")?
            .iter()
            .filter(|v| is_monitor(v))
            .filter_map(|v| v["index"].as_u64())
            .collect(),
    };
    for s in list(&format!("{}s", dir.stream()))? {
        // The inner ends of effects and loopbacks belong where they are.
        let inner = !prop(&s, "node.link-group").is_empty()
            || prop(&s, "node.dont-move") == "true"
            || prop(&s, "node.dont-reconnect") == "true";
        let hears = s["source"].as_u64().is_some_and(|i| monitors.contains(&i));
        let Some(index) = s["index"].as_u64().filter(|_| !inner && !hears) else {
            continue;
        };
        // A stream may have ended meanwhile.
        let _ = pactl(&[
            &format!("move-{}", dir.stream()),
            &index.to_string(),
            &d.name,
        ]);
    }
    Ok(())
}

pub fn set_volume(dir: Dir, d: &Device, percent: u32) -> Result<()> {
    let verb = format!("set-{}-volume", dir.device());
    pactl(&[&verb, &d.name, &format!("{percent}%")]).map(drop)
}

pub fn set_mute(dir: Dir, d: &Device, muted: bool) -> Result<()> {
    let verb = format!("set-{}-mute", dir.device());
    pactl(&[&verb, &d.name, if muted { "1" } else { "0" }]).map(drop)
}

pub fn set_profile(card: &str, profile: &str) -> Result<()> {
    pactl(&["set-card-profile", card, profile]).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sink(name: &str, desc: &str, bus: &str, port: Value) -> Value {
        json!({"name": name, "description": desc, "mute": false,
            "volume": {"front-left": {"value_percent": "40%"}, "front-right": {"value_percent": "45%"}},
            "properties": {"device.bus": bus},
            "ports": [port], "active_port": port["name"]})
    }

    #[test]
    fn devices_that_can_be_used() {
        let l = [
            sink(
                "alsa_output.pci-0000_00_1f.3.analog-stereo",
                "Built-in Audio",
                "pci",
                json!({"name": "hp", "description": "Headphones", "type": "Headphones", "availability": "available"}),
            ),
            sink(
                "alsa_output.pci-0000_00_1f.3.HiFi__HDMI2__sink",
                "HDMI 2",
                "pci",
                json!({"name": "h", "description": "HDMI", "type": "HDMI", "availability": "not available"}),
            ),
            sink(
                "bluez_output.AC_80.1",
                "AirPods Pro",
                "bluetooth",
                json!({}),
            ),
            sink("alsa_output.usb-Jabra-00.analog", "Jabra", "usb", json!({})),
            json!({"name": "auto_null", "description": "Dummy Output"}),
            json!({"name": "x.monitor", "description": "Monitor of x"}),
        ];
        let d = devices(&l, "bluez_output.AC_80.1");
        let got: Vec<_> = d.iter().map(|d| (d.label.as_str(), d.kind)).collect();
        assert_eq!(
            got,
            [
                ("Built-in Audio (Headphones)", Kind::Internal),
                ("AirPods Pro", Kind::Bluetooth),
                ("Jabra", Kind::Usb),
            ]
        );
        assert_eq!(
            (d[1].id.as_str(), d[1].active),
            ("bluez_output.AC_80", true)
        );
        assert_eq!(d[0].volume, 45);
    }

    #[test]
    fn headset_profiles() {
        let c = json!({"name": "bluez_card.AC_80", "active_profile": "a2dp-sink",
            "properties": {"device.description": "AirPods Pro"},
            "profiles": {
                "off": {"sinks": 0, "sources": 0, "priority": 0, "available": true},
                "a2dp-sink": {"sinks": 1, "sources": 0, "priority": 16, "available": true},
                "a2dp-sink-sbc": {"sinks": 1, "sources": 0, "priority": 18, "available": false},
                "headset-head-unit-cvsd": {"sinks": 1, "sources": 1, "priority": 2, "available": true},
                "headset-head-unit": {"sinks": 1, "sources": 1, "priority": 3, "available": true}}});
        let h = headsets(&[c, json!({"name": "alsa_card.pci"})]);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].music.as_deref(), Some("a2dp-sink"));
        assert_eq!(h[0].call.as_deref(), Some("headset-head-unit"));
        assert!(!h[0].in_call());
    }
}
