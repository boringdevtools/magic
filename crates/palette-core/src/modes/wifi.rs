//! Built-in mode: wifi (`w`, Linux only: NetworkManager through `nmcli`).
//!
//! Port of kaihuman `wifi.rs` + `wifi.ts`. Every call runs `nmcli -t` with `LC_ALL=C`, arguments
//! never go through a shell. Query: the radio row, a refresh row, then the networks; the last
//! scan is sent at once (`more`) and a fresh scan replaces it (`items`). Enter on a secured,
//! unsaved network answers a masked `prompt` (action `connect`); connecting waits at most 30 s.
//! Compiles everywhere, registered on Linux only.

use std::ffi::OsString;
use std::process::{Command, Stdio};

use super::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use crate::proto::{Badge, Effect, Item, PromptStep, StepKind, Tone};

/// How long a connection may take before `nmcli` gives up; its own default is 90 s.
const CONNECT_WAIT_SECONDS: &str = "30";
/// The connection type `nmcli connection show` gives a Wi-Fi profile.
const WIFI_PROFILE_TYPE: &str = "802-11-wireless";
const NET_FIELDS: &str = "IN-USE,SSID,SIGNAL,SECURITY";

#[derive(Clone, Debug, PartialEq)]
struct Network {
    ssid: String,
    signal: u8,
    security: String,
    active: bool,
    known: bool,
}

/// `▂▄▆█` for a strong signal, `▂▁▁▁` for a weak one.
fn signal_bars(signal: u8) -> String {
    let level = match signal {
        75.. => 4,
        50..=74 => 3,
        25..=49 => 2,
        _ => 1,
    };
    "▂▄▆█"
        .chars()
        .take(level)
        .chain(std::iter::repeat('▁'))
        .take(4)
        .collect()
}

/// Splits one terse line: `:` separates fields, `\:` and `\\` are a literal colon / backslash.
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

/// `nmcli -t -f NAME,TYPE connection show`: the names of the Wi-Fi profiles.
fn parse_profiles(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| match terse_fields(line).as_slice() {
            [name, kind] if kind == WIFI_PROFILE_TYPE => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// One network per SSID (the one in use, else its strongest access point), hidden ones left out,
/// connected first, then by signal. Known = a profile has its name.
fn parse_networks(output: &str, profiles: &[String]) -> Vec<Network> {
    let mut networks: Vec<Network> = Vec::new();
    for line in output.lines() {
        let [in_use, ssid, signal, security] = terse_fields(line).try_into().unwrap_or_default();
        if ssid.is_empty() {
            continue;
        }
        let security = security.trim();
        let network = Network {
            known: profiles.contains(&ssid),
            active: in_use.trim() == "*",
            signal: signal.trim().parse().unwrap_or(0),
            security: if security == "--" { "" } else { security }.to_string(),
            ssid,
        };
        match networks.iter_mut().find(|seen| seen.ssid == network.ssid) {
            Some(seen) if (network.active, network.signal) > (seen.active, seen.signal) => {
                *seen = network
            }
            Some(_) => {}
            None => networks.push(network),
        }
    }
    networks.sort_by_key(|n| std::cmp::Reverse((n.active, n.signal)));
    networks
}

/// How `nmcli` is run (injectable: tests run a fake through `sh <script>`).
#[derive(Debug, Clone)]
struct Nmcli {
    program: OsString,
    prefix: Vec<OsString>,
}

impl Nmcli {
    fn system() -> Nmcli {
        Nmcli {
            program: "nmcli".into(),
            prefix: Vec::new(),
        }
    }

    /// Runs `nmcli` with `args`; its output, or its own error message.
    fn run(&self, args: &[&str]) -> Result<String, String> {
        let output = Command::new(&self.program)
            .args(&self.prefix)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| {
                format!("Could not run nmcli ({e}): is NetworkManager installed and running?")
            })?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("nmcli failed");
        Err(reason.trim().trim_start_matches("Error: ").to_string())
    }

    fn profiles(&self) -> Result<Vec<String>, String> {
        Ok(parse_profiles(&self.run(&[
            "-t",
            "-f",
            "NAME,TYPE",
            "connection",
            "show",
        ])?))
    }

    fn enabled(&self) -> Result<bool, String> {
        Ok(self.run(&["-t", "-f", "WIFI", "radio"])?.trim() == "enabled")
    }

    /// `rescan` waits for a fresh scan; NetworkManager refuses one right after another and the
    /// last scan answers instead.
    fn networks(&self, rescan: bool) -> Result<Vec<Network>, String> {
        let list = |r: &str| {
            self.run(&[
                "-t", "-f", NET_FIELDS, "device", "wifi", "list", "--rescan", r,
            ])
        };
        let output = if rescan {
            list("yes").or_else(|_| list("no"))?
        } else {
            list("no")?
        };
        Ok(parse_networks(&output, &self.profiles()?))
    }

    fn set_enabled(&self, on: bool) -> Result<(), String> {
        self.run(&["radio", "wifi", if on { "on" } else { "off" }])
            .map(|_| ())
    }

    /// Through the saved profile, or a new one with `password`. `nmcli` takes the password as an
    /// argument, so it shows in the process list for the moment the call lasts.
    fn connect(&self, ssid: &str, password: Option<&str>) -> Result<(), String> {
        if ssid.is_empty() || ssid.len() > 32 {
            return Err("An SSID has 1 to 32 bytes".into());
        }
        let was_known = self.profiles()?.iter().any(|n| n == ssid);
        let mut args = vec![
            "-w",
            CONNECT_WAIT_SECONDS,
            "device",
            "wifi",
            "connect",
            ssid,
        ];
        if let Some(p) = password.filter(|p| !p.is_empty()) {
            args.extend(["password", p]);
        }
        self.run(&args).map(|_| ()).map_err(|e| {
            // A profile made for a wrong password would be tried again, without asking.
            if !was_known {
                let _ = self.run(&["connection", "delete", "id", ssid]);
            }
            format!("Could not connect to {ssid}: {e}")
        })
    }
}

fn radio_item(enabled: bool, scanning: bool) -> Item {
    let mut i = Item::new(
        "wifi:radio",
        if enabled {
            "Wi\u{2011}Fi is on"
        } else {
            "Wi\u{2011}Fi is off"
        },
    );
    i.subtitle = Some(if enabled {
        format!(
            "Enter turns it off{}",
            if scanning { " · scanning…" } else { "" }
        )
    } else {
        "Enter turns it on".into()
    });
    i.badge = Some(Badge {
        text: if enabled { "on" } else { "off" }.into(),
        tone: if enabled { Tone::Ok } else { Tone::Bad },
    });
    i
}

fn refresh_item() -> Item {
    let mut i = Item::new("wifi:refresh", "Refresh networks");
    i.subtitle = Some("Enter scans again".into());
    i
}

/// A secured network with no saved profile cannot connect without its password.
fn needs_password(n: &Network) -> bool {
    !n.known && !n.security.is_empty()
}

fn network_item(n: &Network) -> Item {
    let mut parts = vec![
        format!("{} {}%", signal_bars(n.signal), n.signal),
        if n.security.is_empty() {
            "open".to_string()
        } else {
            n.security.clone()
        },
    ];
    if n.known {
        parts.push("saved".into());
    }
    if n.active {
        parts.push("connected".into());
    }
    let mut i = Item::new(format!("wifi:net:{}", n.ssid), n.ssid.clone());
    i.subtitle = Some(parts.join(" · "));
    if n.active {
        i.badge = Some(Badge {
            text: "connected".into(),
            tone: Tone::Ok,
        });
    }
    i
}

fn all_items(enabled: bool, networks: &[Network], scanning: bool) -> Vec<Item> {
    let mut v = vec![radio_item(enabled, scanning)];
    if enabled {
        v.push(refresh_item());
        v.extend(networks.iter().map(network_item));
    }
    v
}

struct Wifi {
    meta: ModeMeta,
    nmcli: Nmcli,
}

/// Registry constructor (signature frozen).
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Wifi {
        meta: ctx.meta,
        nmcli: Nmcli::system(),
    })
}

impl Mode for Wifi {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, _q: &Query, sink: Sink) {
        let nm = self.nmcli.clone();
        std::thread::spawn(move || {
            let enabled = match nm.enabled() {
                Ok(e) => e,
                Err(e) => return sink.error(e),
            };
            if !enabled {
                return sink.items(all_items(false, &[], false));
            }
            // The last scan shows at once, the fresh one replaces it.
            let cached = nm.networks(false);
            if let Ok(n) = &cached {
                sink.more(all_items(true, n, true), true);
            }
            match nm.networks(true) {
                Ok(n) => sink.items(all_items(true, &n, false)),
                Err(e) => match cached {
                    Ok(n) => sink.items(all_items(true, &n, false)),
                    Err(_) => sink.error(e),
                },
            }
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let nm = self.nmcli.clone();
        let action = a.action.clone();
        let item = a.item.clone().unwrap_or_default();
        let password = a.inputs.get("password").cloned();
        std::thread::spawn(move || match (action.as_str(), item.as_str()) {
            ("connect", _) => {
                let Some(ssid) = item.strip_prefix("wifi:net:") else {
                    return sink.error(format!("unknown item {item}"));
                };
                let password = password.unwrap_or_default();
                if password.is_empty() {
                    return sink.error(format!("Type the password for {ssid}"));
                }
                finish_connect(&nm, ssid, Some(&password), &sink);
            }
            (_, "wifi:radio") => match nm.enabled().and_then(|on| {
                nm.set_enabled(!on)?;
                Ok(on)
            }) {
                Ok(was) => sink.done(Some(if was {
                    "Wi\u{2011}Fi is off".into()
                } else {
                    "Wi\u{2011}Fi is on: w lists the networks once it has scanned".into()
                })),
                Err(e) => sink.error(e),
            },
            (_, "wifi:refresh") => {
                sink.effect(Effect::Refresh {
                    mode: "wifi".into(),
                });
                sink.done(None);
            }
            (_, id) => {
                let Some(ssid) = id.strip_prefix("wifi:net:") else {
                    return sink.error(format!("unknown item {id}"));
                };
                let net = match nm.networks(false) {
                    Ok(n) => n.into_iter().find(|n| n.ssid == ssid),
                    Err(e) => return sink.error(e),
                };
                match net {
                    Some(n) if n.active => sink.done(Some(format!("Already connected to {ssid}"))),
                    Some(n) if needs_password(&n) => sink.prompt(
                        format!("Connect to {ssid}"),
                        "connect",
                        Some(id.to_string()),
                        vec![PromptStep {
                            name: "password".into(),
                            label: format!("Password for {ssid}"),
                            kind: StepKind::Masked,
                            placeholder: None,
                            value: None,
                            choices: Vec::new(),
                            word: None,
                        }],
                    ),
                    _ => finish_connect(&nm, ssid, None, &sink),
                }
            }
        });
    }
}

fn finish_connect(nm: &Nmcli, ssid: &str, password: Option<&str>, sink: &Sink) {
    match nm.connect(ssid, password) {
        Ok(()) => {
            sink.effect(Effect::Hide);
            sink.done(Some(format!("Connected to {ssid}")));
        }
        Err(e) => sink.error(e),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::modes::{Answer, Links};
    use crate::paths::{Env, Paths};
    use crate::proto::PluginMsg;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    const SCRIPT: &str = r#"d=$(dirname "$0")
echo "LC_ALL=$LC_ALL $*" >> "$d/log"
case "$*" in
  "-t -f WIFI radio") cat "$d/radio" ;;
  "-t -f NAME,TYPE connection show") cat "$d/profiles" ;;
  "-t -f IN-USE,SSID,SIGNAL,SECURITY device wifi list --rescan no") cat "$d/list" ;;
  "-t -f IN-USE,SSID,SIGNAL,SECURITY device wifi list --rescan yes")
    if [ -f "$d/list2" ]; then cat "$d/list2"; else cat "$d/list"; fi ;;
  "radio wifi on") echo enabled > "$d/radio" ;;
  "radio wifi off") echo disabled > "$d/radio" ;;
  "-w 30 device wifi connect "*)
    if [ -f "$d/fail" ]; then echo "Error: Secrets were required, but not provided." >&2; exit 4; fi ;;
esac
"#;

    struct Fake {
        dir: tempfile::TempDir,
    }

    impl Fake {
        fn new(radio: &str, profiles: &str, list: &str) -> Fake {
            let dir = tempfile::tempdir().unwrap();
            let f = Fake { dir };
            std::fs::write(f.p("nmcli.sh"), SCRIPT).unwrap();
            f.set("radio", radio);
            f.set("profiles", profiles);
            f.set("list", list);
            f
        }
        fn p(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }
        fn set(&self, name: &str, text: &str) {
            std::fs::write(self.p(name), text).unwrap();
        }
        fn log(&self) -> Vec<String> {
            std::fs::read_to_string(self.p("log"))
                .unwrap_or_default()
                .lines()
                .map(String::from)
                .collect()
        }
        fn nmcli(&self) -> Nmcli {
            Nmcli {
                program: "sh".into(),
                prefix: vec![self.p("nmcli.sh").into_os_string()],
            }
        }
        fn mode(&self) -> Wifi {
            let meta = crate::modes::builtin_metas()
                .into_iter()
                .find(|m| m.id == "wifi")
                .unwrap();
            let built = new(Ctx {
                meta: meta.clone(),
                paths: Paths::from(&Env::default()),
                links: Links::default(),
            });
            assert_eq!(built.meta().prefix, "w");
            Wifi {
                meta,
                nmcli: self.nmcli(),
            }
        }
    }

    fn drain(rx: &Receiver<Answer>) -> Vec<PluginMsg> {
        let mut out = Vec::new();
        loop {
            let a = rx.recv_timeout(Duration::from_secs(20)).expect("terminal");
            let term = a.msg.is_terminal();
            out.push(a.msg);
            if term {
                return out;
            }
        }
    }

    fn query(m: &mut Wifi) -> Vec<PluginMsg> {
        let (sink, rx) = Sink::pair(1, "wifi");
        m.query(
            &Query {
                id: 1,
                text: String::new(),
                submit: false,
                main: false,
            },
            sink,
        );
        drain(&rx)
    }

    fn act(m: &mut Wifi, action: &str, item: &str, pw: Option<&str>) -> Vec<PluginMsg> {
        let (sink, rx) = Sink::pair(2, "wifi");
        let mut inputs = std::collections::BTreeMap::new();
        if let Some(p) = pw {
            inputs.insert("password".to_string(), p.to_string());
        }
        m.action(
            &ActionReq {
                id: 2,
                action: action.into(),
                item: Some(item.into()),
                inputs,
            },
            sink,
        );
        drain(&rx)
    }

    fn items(msg: &PluginMsg) -> Vec<Item> {
        match msg {
            PluginMsg::Items { items, .. } => items.clone(),
            m => panic!("{m:?}"),
        }
    }

    fn rows(v: &[Item]) -> Vec<(String, Option<String>)> {
        v.iter()
            .map(|i| (i.title.clone(), i.subtitle.clone()))
            .collect()
    }

    fn connect_lines(f: &Fake) -> Vec<String> {
        f.log()
            .into_iter()
            .filter(|l| l.contains("-w 30"))
            .collect()
    }

    #[test]
    fn signal_bars_grow_with_the_signal() {
        let b: Vec<String> = [10, 30, 60, 90].into_iter().map(signal_bars).collect();
        assert_eq!(b, ["▂▁▁▁", "▂▄▁▁", "▂▄▆▁", "▂▄▆█"]);
    }

    #[test]
    fn reads_escaped_colons_and_backslashes() {
        assert_eq!(
            terse_fields(r"*:Café\: 2\\4:78:WPA2"),
            ["*", "Café: 2\\4", "78", "WPA2"]
        );
        assert_eq!(terse_fields(":"), ["", ""]);
    }

    #[test]
    fn keeps_only_wifi_profiles() {
        let out = "Home:802-11-wireless\nWired connection 1:802-3-ethernet\nlo:loopback\nCafé\\: 2:802-11-wireless\n";
        assert_eq!(parse_profiles(out), ["Home", "Café: 2"]);
    }

    #[test]
    fn lists_each_network_once_connected_first_then_strongest() {
        let out = " :Cafe:40:WPA2\n :Open Net:90:--\n :Home:55:WPA1 WPA2\n*:Home:52:WPA1 WPA2\n ::70:WPA2\n :Cafe:65:WPA2\n";
        let n = parse_networks(out, &["Home".to_string()]);
        let s: Vec<_> = n
            .iter()
            .map(|n| {
                (
                    n.ssid.as_str(),
                    n.signal,
                    n.security.as_str(),
                    n.active,
                    n.known,
                )
            })
            .collect();
        assert_eq!(
            s,
            [
                ("Home", 52, "WPA1 WPA2", true, true),
                ("Open Net", 90, "", false, false),
                ("Cafe", 65, "WPA2", false, false),
            ]
        );
    }

    #[test]
    fn skips_lines_it_cannot_read() {
        assert!(parse_networks("garbage\n", &[]).is_empty());
    }

    #[test]
    fn refuses_an_ssid_no_network_can_have() {
        let n = Nmcli::system();
        assert_eq!(
            n.connect("", None).unwrap_err(),
            "An SSID has 1 to 32 bytes"
        );
        assert_eq!(
            n.connect(&"x".repeat(33), None).unwrap_err(),
            "An SSID has 1 to 32 bytes"
        );
    }

    #[test]
    fn lists_radio_refresh_then_networks_in_order_with_lc_all_c() {
        let f = Fake::new(
            "enabled\n",
            "Home:802-11-wireless\n",
            " :Cafe:40:--\n*:Home:80:WPA2\n",
        );
        let msgs = query(&mut f.mode());
        assert_eq!(msgs.len(), 2);
        assert!(matches!(
            &msgs[0],
            PluginMsg::Items {
                more: true,
                replace: true,
                ..
            }
        ));
        let first = items(&msgs[0]);
        assert_eq!(
            first[0].subtitle.as_deref(),
            Some("Enter turns it off · scanning…")
        );
        let last = items(&msgs[1]);
        assert_eq!(
            rows(&last),
            [
                (
                    "Wi\u{2011}Fi is on".into(),
                    Some("Enter turns it off".into())
                ),
                ("Refresh networks".into(), Some("Enter scans again".into())),
                (
                    "Home".into(),
                    Some("▂▄▆█ 80% · WPA2 · saved · connected".into())
                ),
                ("Cafe".into(), Some("▂▄▁▁ 40% · open".into())),
            ]
        );
        assert_eq!(last[0].badge.as_ref().unwrap().tone, Tone::Ok);
        assert_eq!(last[2].badge.as_ref().unwrap().tone, Tone::Ok);
        assert!(f.log().iter().all(|l| l.starts_with("LC_ALL=C ")));
        assert!(f.log().iter().any(|l| l.ends_with("--rescan yes")));
    }

    #[test]
    fn a_fresh_scan_replaces_the_last_one() {
        let f = Fake::new("enabled\n", "", " :Old:50:--\n");
        f.set("list2", " :New:50:--\n");
        let msgs = query(&mut f.mode());
        assert_eq!(items(&msgs[0])[2].title, "Old");
        assert_eq!(items(&msgs[1])[2].title, "New");
        assert_eq!(
            items(&msgs[1])[0].subtitle.as_deref(),
            Some("Enter turns it off")
        );
    }

    #[test]
    fn radio_off_shows_one_row_without_scanning_and_enter_turns_it_on() {
        let f = Fake::new("disabled\n", "", "");
        let mut m = f.mode();
        let msgs = query(&mut m);
        assert_eq!(msgs.len(), 1);
        let v = items(&msgs[0]);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].title, "Wi\u{2011}Fi is off");
        assert_eq!(v[0].badge.as_ref().unwrap().tone, Tone::Bad);
        assert!(!f.log().iter().any(|l| l.contains("device wifi list")));
        let msgs = act(&mut m, "default", "wifi:radio", None);
        assert!(
            matches!(msgs.last(), Some(PluginMsg::Done { toast: Some(t), .. }) if t.contains("is on"))
        );
        assert!(f.log().iter().any(|l| l.ends_with("radio wifi on")));
        assert_eq!(
            std::fs::read_to_string(f.p("radio")).unwrap().trim(),
            "enabled"
        );
    }

    #[test]
    fn refresh_row_asks_the_host_to_requery() {
        let f = Fake::new("enabled\n", "", "");
        let msgs = act(&mut f.mode(), "default", "wifi:refresh", None);
        assert!(matches!(
            &msgs[0],
            PluginMsg::Effect { effect: Effect::Refresh { mode }, .. } if mode == "wifi"
        ));
    }

    #[test]
    fn secured_new_network_asks_a_masked_password_then_connects() {
        let f = Fake::new("enabled\n", "", " :Cafe:60:WPA2\n");
        let mut m = f.mode();
        let msgs = act(&mut m, "default", "wifi:net:Cafe", None);
        match &msgs[0] {
            PluginMsg::Prompt {
                action,
                item,
                steps,
                title,
                ..
            } => {
                assert_eq!(action, "connect");
                assert_eq!(item.as_deref(), Some("wifi:net:Cafe"));
                assert_eq!(title, "Connect to Cafe");
                assert_eq!(steps.len(), 1);
                assert_eq!(steps[0].kind, StepKind::Masked);
                assert_eq!(steps[0].name, "password");
                assert_eq!(steps[0].label, "Password for Cafe");
            }
            m => panic!("{m:?}"),
        }
        assert!(connect_lines(&f).is_empty());
        let msgs = act(&mut m, "connect", "wifi:net:Cafe", Some("hunter2"));
        assert!(
            matches!(msgs.last(), Some(PluginMsg::Done { toast: Some(t), .. }) if t == "Connected to Cafe")
        );
        assert_eq!(
            connect_lines(&f),
            ["LC_ALL=C -w 30 device wifi connect Cafe password hunter2"]
        );
    }

    #[test]
    fn empty_password_is_refused_without_calling_nmcli() {
        let f = Fake::new("enabled\n", "", " :Cafe:60:WPA2\n");
        let msgs = act(&mut f.mode(), "connect", "wifi:net:Cafe", Some(""));
        assert!(
            matches!(&msgs[0], PluginMsg::Error { message, .. } if message == "Type the password for Cafe")
        );
        assert!(f.log().is_empty());
    }

    #[test]
    fn saved_or_open_network_connects_without_a_prompt() {
        let f = Fake::new(
            "enabled\n",
            "Home:802-11-wireless\n",
            " :Home:60:WPA2\n :Free:60:--\n",
        );
        let mut m = f.mode();
        for ssid in ["Home", "Free"] {
            let msgs = act(&mut m, "default", &format!("wifi:net:{ssid}"), None);
            assert!(!msgs.iter().any(|m| matches!(m, PluginMsg::Prompt { .. })));
            assert!(matches!(msgs.last(), Some(PluginMsg::Done { .. })));
        }
        assert_eq!(
            connect_lines(&f),
            [
                "LC_ALL=C -w 30 device wifi connect Home",
                "LC_ALL=C -w 30 device wifi connect Free"
            ]
        );
    }

    #[test]
    fn already_connected_says_so_and_does_not_connect() {
        let f = Fake::new("enabled\n", "Home:802-11-wireless\n", "*:Home:60:WPA2\n");
        let msgs = act(&mut f.mode(), "default", "wifi:net:Home", None);
        assert!(
            matches!(msgs.last(), Some(PluginMsg::Done { toast: Some(t), .. }) if t == "Already connected to Home")
        );
        assert!(connect_lines(&f).is_empty());
    }

    #[test]
    fn failed_connect_reports_and_deletes_the_new_profile() {
        let f = Fake::new("enabled\n", "", " :Cafe:60:WPA2\n");
        f.set("fail", "");
        let msgs = act(&mut f.mode(), "connect", "wifi:net:Cafe", Some("bad"));
        assert!(matches!(&msgs[0], PluginMsg::Error { message, .. }
            if message == "Could not connect to Cafe: Secrets were required, but not provided."));
        assert!(
            f.log()
                .iter()
                .any(|l| l.ends_with("connection delete id Cafe"))
        );
    }

    #[test]
    fn a_missing_nmcli_is_one_error() {
        let mut m = Wifi {
            meta: ModeMeta::default(),
            nmcli: Nmcli {
                program: Path::new("/no/such/nmcli").into(),
                prefix: Vec::new(),
            },
        };
        let msgs = query(&mut m);
        assert!(
            matches!(&msgs[0], PluginMsg::Error { message, .. } if message.starts_with("Could not run nmcli"))
        );
    }
}
