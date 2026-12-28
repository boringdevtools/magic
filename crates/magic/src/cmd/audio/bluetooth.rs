//! Paired Bluetooth headsets, with `bluetoothctl`.

use anyhow::{Context, Result, bail};
use std::process::Command;

#[derive(Clone, Debug, PartialEq)]
pub struct Paired {
    pub address: String,
    pub name: String,
    pub connected: bool,
}

fn ctl(args: &[&str]) -> Result<String> {
    let o = Command::new("bluetoothctl")
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .output();
    let o = match o {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("`bluetoothctl` is not installed (Fedora: sudo dnf install bluez)")
        }
        o => o.context("run bluetoothctl")?,
    };
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// `Device AA:BB:CC:DD:EE:FF AirPods Pro`
fn devices(text: &str) -> Vec<(String, String)> {
    let one = |l: &str| {
        let (address, name) = l.trim().strip_prefix("Device ")?.split_once(' ')?;
        let ok = address.len() == 17 && address.split(':').all(|b| b.len() == 2);
        ok.then(|| (address.to_string(), name.trim().to_string()))
    };
    text.lines().filter_map(one).collect()
}

/// `Icon: audio-headset` and the like, and whether it is connected.
fn sound(info: &str) -> Option<bool> {
    let has = |what: &str| info.lines().any(|l| l.trim().starts_with(what));
    has("Icon: audio-").then(|| has("Connected: yes"))
}

pub fn paired() -> Result<Vec<Paired>> {
    let mut all = Vec::new();
    for (address, name) in devices(&ctl(&["devices", "Paired"])?) {
        if let Some(connected) = sound(&ctl(&["info", &address])?) {
            all.push(Paired {
                address,
                name,
                connected,
            });
        }
    }
    Ok(all)
}

/// The one that `name` is a part of; without a name the only one, or the connected one.
pub fn choose<'a>(all: &'a [Paired], name: Option<&str>) -> Result<&'a Paired, String> {
    if all.is_empty() {
        return Err(
            "no Bluetooth headset is paired; pair it once in the Bluetooth settings".into(),
        );
    }
    let names = |v: &[&Paired]| {
        let l: Vec<&str> = v.iter().map(|d| d.name.as_str()).collect();
        l.join(", ")
    };
    let hits: Vec<&Paired> = match name.map(str::to_lowercase) {
        Some(n) => {
            let exact = |d: &&Paired| d.name.to_lowercase() == n;
            if let Some(d) = all.iter().find(exact) {
                return Ok(d);
            }
            let part = |d: &&Paired| d.name.to_lowercase().contains(&n);
            all.iter().filter(part).collect()
        }
        None if all.iter().filter(|d| d.connected).count() == 1 => {
            all.iter().filter(|d| d.connected).collect()
        }
        None => all.iter().collect(),
    };
    match hits[..] {
        [d] => Ok(d),
        [] => Err(format!(
            "no paired headset has that name; there are: {}",
            names(&all.iter().collect::<Vec<_>>())
        )),
        _ => Err(format!("which one? {}", names(&hits))),
    }
}

fn is_connected(d: &Paired) -> Result<bool> {
    Ok(sound(&ctl(&["info", &d.address])?) == Some(true))
}

pub fn connect(d: &Paired) -> Result<()> {
    ctl(&["power", "on"])?;
    // Its own words and exit code differ between versions; how it is afterwards counts.
    let said = ctl(&["--timeout", "10", "connect", &d.address])?;
    if is_connected(d)? {
        return Ok(());
    }
    let why = said.lines().map(str::trim).find(|l| l.contains("Failed"));
    bail!(
        "{} does not answer: is it out of its case, and near? {}",
        d.name,
        why.unwrap_or_default()
    )
}

pub fn disconnect(d: &Paired) -> Result<()> {
    ctl(&["disconnect", &d.address])?;
    if is_connected(d)? {
        bail!("{} stays connected", d.name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_bluetoothctl() {
        let list = "Device AA:BB:CC:DD:EE:01 Adams AirPods Pro\nDevice nonsense\n[CHG] x\n";
        assert_eq!(
            devices(list),
            [("AA:BB:CC:DD:EE:01".into(), "Adams AirPods Pro".into())]
        );
        assert_eq!(
            sound("\tIcon: audio-headset\n\tConnected: yes\n"),
            Some(true)
        );
        assert_eq!(
            sound("\tIcon: audio-headphones\n\tConnected: no\n"),
            Some(false)
        );
        assert_eq!(sound("\tIcon: input-mouse\n\tConnected: yes\n"), None);
    }

    #[test]
    fn chooses() {
        let d = |name: &str, connected| Paired {
            address: String::new(),
            name: name.into(),
            connected,
        };
        let all = [
            d("AirPods Pro", false),
            d("AirPods Max", true),
            d("Buds", false),
        ];
        let ask = |all: &[Paired], n: Option<&str>| choose(all, n).map(|d| d.name.clone());
        assert_eq!(ask(&all, Some("pro")).unwrap(), "AirPods Pro");
        assert_eq!(ask(&all, None).unwrap(), "AirPods Max");
        assert!(
            ask(&all, Some("airpods"))
                .unwrap_err()
                .contains("which one?")
        );
        assert!(ask(&all, Some("sony")).unwrap_err().contains("Buds"));
        assert_eq!(ask(&all[2..], None).unwrap(), "Buds");
        assert!(ask(&[], None).unwrap_err().contains("paired"));
    }
}
