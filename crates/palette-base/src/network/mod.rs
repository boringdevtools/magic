//! Built-in mode: VPN connections (`v`, Linux: NetworkManager through `nmcli`).
//!
//! Lists the `vpn` and `wireguard` profiles; Enter brings an inactive one up and an active one
//! down (`nmcli connection up|down id <name>`, a background effect). Without `nmcli` the list is
//! empty.

use std::process::{Command, Stdio};

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Badge, Effect, Item, Tone};

const FIELDS: &str = "NAME,TYPE,ACTIVE";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Vpn {
    name: String,
    active: bool,
}

/// Splits one terse `nmcli -t` line (`\:` and `\\` are literal).
fn terse_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => field.extend(chars.next()),
            ':' => fields.push(std::mem::take(&mut field)),
            c => field.push(c),
        }
    }
    fields.push(field);
    fields
}

/// `nmcli -t -f NAME,TYPE,ACTIVE connection show`: the VPN profiles, active first.
fn parse_vpns(output: &str) -> Vec<Vpn> {
    let mut v: Vec<Vpn> = output
        .lines()
        .filter_map(|l| match terse_fields(l).as_slice() {
            [name, kind, active] if kind == "vpn" || kind == "wireguard" => Some(Vpn {
                name: name.clone(),
                active: active == "yes",
            }),
            _ => None,
        })
        .collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.active));
    v
}

fn vpn_item(v: &Vpn) -> Item {
    let verb = if v.active { "Disconnect" } else { "Connect" };
    let mut i = Item::new(format!("vpn:{}", v.name), format!("{verb} {}", v.name));
    i.subtitle = Some("VPN".into());
    i.score = Some(0.0);
    if v.active {
        i.badge = Some(Badge {
            text: "connected".into(),
            tone: Tone::Ok,
        });
    }
    i
}

fn vpn_rows(output: &str) -> Vec<Item> {
    parse_vpns(output).iter().map(vpn_item).collect()
}

fn argv(up: bool, name: &str) -> Vec<String> {
    let verb = if up { "up" } else { "down" };
    ["nmcli", "connection", verb, "id", name]
        .map(String::from)
        .to_vec()
}

fn list() -> Result<String, String> {
    let out = Command::new("nmcli")
        .args(["-t", "-f", FIELDS, "connection", "show"])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

struct Network {
    meta: ModeMeta,
}

/// Registry constructor (signature frozen).
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Network { meta: ctx.meta })
}

impl Mode for Network {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let text = q.text.trim().to_lowercase();
        std::thread::spawn(move || {
            // nmcli missing = no rows.
            let mut items = list().map(|o| vpn_rows(&o)).unwrap_or_default();
            items.retain(|i| text.is_empty() || i.title.to_lowercase().contains(&text));
            sink.items(items);
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some(name) = a.item.as_deref().and_then(|i| i.strip_prefix("vpn:")) else {
            return sink.error("unknown item");
        };
        let active = list()
            .map(|o| parse_vpns(&o))
            .unwrap_or_default()
            .iter()
            .any(|v| v.name == name && v.active);
        sink.effect(Effect::RunBackground {
            argv: argv(!active, name),
            notify: true,
        });
        sink.effect(Effect::Hide);
        sink.done(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vpn_rows_and_argv() {
        let out = "Harbor-5G:802-11-wireless:yes\nwork\\:eu:vpn:no\nhome:wireguard:yes\nlo:loopback:yes\n";
        let rows = vpn_rows(out);
        let titles: Vec<_> = rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["Disconnect home", "Connect work:eu"]);
        assert_eq!(rows[0].id, "vpn:home");
        assert_eq!(rows[0].badge.as_ref().unwrap().text, "connected");
        assert!(vpn_rows("").is_empty());
        assert_eq!(
            argv(true, "work:eu"),
            ["nmcli", "connection", "up", "id", "work:eu"]
        );
        assert_eq!(argv(false, "home")[2], "down");
    }
}
