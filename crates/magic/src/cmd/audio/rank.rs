//! Pure part: which device should be in use. The order is learned from what the user picks.

use super::pactl::{Device, Kind};
use serde::{Deserialize, Serialize};

/// Device ids, best first. Devices that are away keep their place.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ranks {
    #[serde(default)]
    pub outputs: Vec<String>,
    #[serde(default)]
    pub inputs: Vec<String>,
}

/// `id` was chosen over everything in `connected`: it goes right before the best of those. One
/// that is away and was better before stays better.
pub fn pick(list: &mut Vec<String>, connected: &[Device], id: &str) {
    list.retain(|i| i != id);
    let at = list
        .iter()
        .position(|i| connected.iter().any(|d| d.id == *i));
    list.insert(at.unwrap_or(list.len()), id.to_string());
}

/// Last of all connected ones.
pub fn demote(list: &mut Vec<String>, id: &str) {
    list.retain(|i| i != id);
    list.push(id.to_string());
}

/// Gives devices seen for the first time a place. `plugged`: they came just now, so new
/// headphones win; a monitor's speakers never do, and a new microphone does not either.
pub fn meet(
    list: &mut Vec<String>,
    connected: &[Device],
    current: Option<&str>,
    plugged: bool,
    outputs: bool,
) {
    if let Some(c) = current.filter(|c| !list.iter().any(|i| i == c))
        && !plugged
    {
        pick(list, connected, c);
    }
    for d in connected {
        if list.contains(&d.id) {
            continue;
        }
        if plugged && outputs && matches!(d.kind, Kind::Bluetooth | Kind::Usb) {
            pick(list, connected, &d.id);
        } else {
            list.push(d.id.clone());
        }
    }
}

/// The best connected one.
pub fn best<'a>(list: &[String], connected: &'a [Device]) -> Option<&'a Device> {
    list.iter()
        .find_map(|i| connected.iter().find(|d| d.id == *i))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(id: &str, kind: Kind) -> Device {
        Device {
            id: id.into(),
            name: id.into(),
            label: id.into(),
            kind,
            ..Device::default()
        }
    }

    fn all() -> Vec<Device> {
        vec![
            dev("laptop", Kind::Internal),
            dev("hdmi", Kind::Hdmi),
            dev("buds", Kind::Bluetooth),
        ]
    }

    fn top(l: &[String], c: &[Device]) -> String {
        best(l, c).unwrap().id.clone()
    }

    #[test]
    fn new_headphones_win_and_monitors_do_not() {
        let all = all();
        let mut l = Vec::new();
        meet(&mut l, &all[..1], Some("laptop"), false, true);
        meet(&mut l, &all[..2], Some("hdmi"), true, true);
        assert_eq!(top(&l, &all[..2]), "laptop");
        meet(&mut l, &all, Some("laptop"), true, true);
        assert_eq!(top(&l, &all), "buds");
        assert_eq!(top(&l, &all[..2]), "laptop");
        // As a microphone a new headset waits to be picked.
        let mut i = Vec::new();
        meet(&mut i, &all[..1], Some("laptop"), false, false);
        meet(&mut i, &all, Some("laptop"), true, false);
        assert_eq!(top(&i, &all), "laptop");
    }

    #[test]
    fn a_choice_holds_against_what_was_connected() {
        let all = all();
        let mut l: Vec<String> = ["buds", "laptop", "hdmi"].map(String::from).into();
        // Buds are away: the monitor beats the laptop, not the buds.
        pick(&mut l, &all[..2], "hdmi");
        assert_eq!(l, ["buds", "hdmi", "laptop"]);
        // Picked with the buds in: now it beats them too.
        pick(&mut l, &all, "hdmi");
        assert_eq!(l, ["hdmi", "buds", "laptop"]);
        demote(&mut l, "hdmi");
        assert_eq!(l, ["buds", "laptop", "hdmi"]);
        assert!(best(&l, &[]).is_none());
    }

    #[test]
    fn what_is_in_use_at_the_start_is_a_choice() {
        let all = all();
        let mut l = Vec::new();
        meet(&mut l, &all, Some("hdmi"), false, true);
        assert_eq!(l, ["hdmi", "laptop", "buds"]);
    }
}
