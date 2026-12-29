//! Built-in mode: system (F5, `z`): lock, suspend, hibernate, log out, reboot, power off and
//! power profiles. A row exists only when its tool does (hibernate also needs `disk` in
//! `/sys/power/state`); hibernate, log out, reboot and power off carry `confirm`
//! (the engine asks first). Log out: `uwsm stop`, else the compositor's exit, else
//! `loginctl terminate-session`. On cospace its own commands end the session, reboot and power off:
//! the screens fade out, and Esc takes a reboot or a power off back for two seconds.

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Badge, Effect, Item, Tone};

fn v(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// `powerprofilesctl list`: `(profiles, active)`.
pub fn parse_profiles(out: &str) -> (Vec<String>, Option<String>) {
    let (mut all, mut active) = (Vec::new(), None);
    for l in out.lines() {
        let t = l.trim_start();
        let star = t.starts_with('*');
        let name = t.trim_start_matches('*').trim();
        // profile lines are "name:" at the top indent; detail lines have a deeper indent
        let indent = l.len() - l.trim_start().len();
        if indent <= 2
            && let Some(n) = name.strip_suffix(':')
            && !n.is_empty()
            && !n.contains(' ')
        {
            all.push(n.to_string());
            if star {
                active = Some(n.to_string());
            }
        }
    }
    (all, active)
}

pub fn profile_set_argv(p: &str) -> Vec<String> {
    v(&["powerprofilesctl", "set", p])
}

/// `/sys/power/state` lists the sleep states the kernel supports; `disk` = hibernation.
pub fn can_hibernate(state: &str) -> bool {
    state.split_whitespace().any(|w| w == "disk")
}

/// What can run (injected by tests).
pub struct Env<'a> {
    pub have: &'a dyn Fn(&str) -> bool,
    pub cospace: bool,
    pub hypr: bool,
    pub sway: bool,
    pub uwsm_active: bool,
    pub session_id: Option<String>,
    /// The kernel can hibernate: `/sys/power/state` lists `disk`.
    pub hibernate: bool,
}

/// A cospace from before 2026-12-29 does not know the word (exit 2) and has done nothing.
const COSPACE_POWER: &str =
    r#"cospace power "$0"; r=$?; [ $r -eq 2 ] && exec systemctl "$1"; exit $r"#;

fn end_argv(e: &Env, cospace: &str, verb: &str) -> Vec<String> {
    if e.cospace && (e.have)("cospace") {
        v(&["sh", "-c", COSPACE_POWER, cospace, verb])
    } else {
        v(&["systemctl", verb])
    }
}

fn logout_argv(e: &Env) -> Option<Vec<String>> {
    if e.cospace && (e.have)("cospace") {
        Some(v(&["cospace", "ctl", "quit"]))
    } else if (e.have)("uwsm") && e.uwsm_active {
        Some(v(&["uwsm", "stop"]))
    } else if e.hypr && (e.have)("hyprctl") {
        Some(v(&["hyprctl", "dispatch", "exit"]))
    } else if e.sway && (e.have)("swaymsg") {
        Some(v(&["swaymsg", "exit"]))
    } else if (e.have)("loginctl") {
        e.session_id
            .as_ref()
            .map(|s| v(&["loginctl", "terminate-session", s]))
    } else {
        None
    }
}

/// `(item, argv)` per available row, in display order.
pub fn rows(e: &Env, profiles: &[String], active: Option<&str>) -> Vec<(Item, Vec<String>)> {
    let mut out: Vec<(Item, Vec<String>)> = Vec::new();
    let mut add = |id: &str, title: &str, sub: &str, argv: Vec<String>, confirm: Option<&str>| {
        out.push((
            Item {
                subtitle: Some(sub.into()),
                confirm: confirm.map(String::from),
                ephemeral: true,
                ..Item::new(id, title)
            },
            argv,
        ));
    };
    if (e.have)("loginctl") {
        add(
            "lock",
            "Lock",
            "Lock the session",
            v(&["loginctl", "lock-session"]),
            None,
        );
    }
    if (e.have)("systemctl") {
        add(
            "suspend",
            "Suspend",
            "Sleep to RAM",
            v(&["systemctl", "suspend"]),
            None,
        );
        if e.hibernate {
            add(
                "hibernate",
                "Hibernate",
                "Save the session to disk and power off",
                v(&["systemctl", "hibernate"]),
                Some("Hibernate now?"),
            );
        }
    }
    if let Some(a) = logout_argv(e) {
        add(
            "logout",
            "Log out",
            "End this session",
            a,
            Some("Log out now?"),
        );
    }
    if (e.have)("systemctl") {
        add(
            "reboot",
            "Reboot",
            "Restart the computer",
            end_argv(e, "restart", "reboot"),
            Some("Reboot now?"),
        );
        add(
            "poweroff",
            "Power off",
            "Shut the computer down",
            end_argv(e, "shut-down", "poweroff"),
            Some("Power off now?"),
        );
    }
    if (e.have)("powerprofilesctl") {
        for p in profiles {
            let is = active == Some(p.as_str());
            let (item, argv) = (
                Item {
                    subtitle: Some("Power profile".into()),
                    badge: is.then(|| Badge {
                        text: "active".into(),
                        tone: Tone::Ok,
                    }),
                    ephemeral: true,
                    ..Item::new(format!("profile:{p}"), format!("Power profile: {p}"))
                },
                profile_set_argv(p),
            );
            out.push((item, argv));
        }
    }
    out
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

fn current_env_rows() -> Vec<(Item, Vec<String>)> {
    let set = |k| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    let uwsm_active = on_path("uwsm")
        && std::process::Command::new("uwsm")
            .args(["check", "is-active"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
    let env = Env {
        have: &|n| on_path(n),
        cospace: magic_sys::cospace::detect(),
        hypr: set("HYPRLAND_INSTANCE_SIGNATURE"),
        sway: set("SWAYSOCK"),
        uwsm_active,
        session_id: std::env::var("XDG_SESSION_ID")
            .ok()
            .filter(|s| !s.is_empty()),
        hibernate: can_hibernate(&std::fs::read_to_string("/sys/power/state").unwrap_or_default()),
    };
    let (profiles, active) = if on_path("powerprofilesctl") {
        std::process::Command::new("powerprofilesctl")
            .arg("list")
            .output()
            .map(|o| parse_profiles(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default()
    } else {
        Default::default()
    };
    rows(&env, &profiles, active.as_deref())
}

struct System {
    meta: ModeMeta,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(System { meta: ctx.meta })
}

impl Mode for System {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, _q: &Query, sink: Sink) {
        std::thread::spawn(move || {
            let r = current_env_rows();
            if r.is_empty() {
                sink.empty("No system tools found (loginctl, systemctl)");
            } else {
                sink.items(r.into_iter().map(|(i, _)| i).collect());
            }
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some(id) = a.item.as_deref() else {
            return sink.done(None);
        };
        match current_env_rows().into_iter().find(|(i, _)| i.id == id) {
            Some((_, argv)) => {
                sink.effect(Effect::RunBackground { argv, notify: true });
                sink.done(None);
            }
            None => sink.error("that action is not available here"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(n: &str) -> bool {
        n != "uwsm"
    }

    fn env<'a>(have: &'a dyn Fn(&str) -> bool) -> Env<'a> {
        Env {
            have,
            cospace: false,
            hypr: true,
            sway: false,
            uwsm_active: false,
            session_id: Some("3".into()),
            hibernate: true,
        }
    }

    fn ids(r: &[(Item, Vec<String>)]) -> Vec<&str> {
        r.iter().map(|(i, _)| i.id.as_str()).collect()
    }

    #[test]
    fn system_rows() {
        let r = rows(
            &env(&all),
            &["balanced".into(), "performance".into()],
            Some("balanced"),
        );
        assert_eq!(
            ids(&r),
            [
                "lock",
                "suspend",
                "hibernate",
                "logout",
                "reboot",
                "poweroff",
                "profile:balanced",
                "profile:performance"
            ]
        );
        let logout = r.iter().find(|(i, _)| i.id == "logout").unwrap();
        assert_eq!(logout.1, ["hyprctl", "dispatch", "exit"]);
        assert_eq!(r[6].0.badge.as_ref().unwrap().text, "active");
    }

    #[test]
    fn cospace_ends_with_its_own_commands() {
        let argv = |e: &Env, id: &str| {
            let r = rows(e, &[], None);
            r.into_iter().find(|(i, _)| i.id == id).unwrap().1
        };
        let mut e = env(&all);
        assert_eq!(argv(&e, "reboot"), ["systemctl", "reboot"]);
        e.cospace = true;
        assert_eq!(argv(&e, "logout"), ["cospace", "ctl", "quit"]);
        assert_eq!(argv(&e, "reboot")[3..], ["restart", "reboot"]);
        assert_eq!(argv(&e, "poweroff")[3..], ["shut-down", "poweroff"]);
    }

    #[test]
    fn an_old_cospace_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let run = |code: i32| {
            for (name, text) in [
                ("cospace", format!("echo \"cospace $*\"; exit {code}")),
                ("systemctl", "echo \"systemctl $*\"".into()),
            ] {
                use std::os::unix::fs::PermissionsExt;
                let file = dir.path().join(name);
                std::fs::write(&file, format!("#!/bin/sh\n{text}\n")).unwrap();
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let path = format!("{}:/usr/bin:/bin", dir.path().display());
            let out = std::process::Command::new("sh")
                .args(["-c", COSPACE_POWER, "restart", "reboot"])
                .env("PATH", path)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(run(0), "cospace power restart\n");
        assert_eq!(run(1), "cospace power restart\n");
        assert_eq!(run(2), "cospace power restart\nsystemctl reboot\n");
    }

    #[test]
    fn poweroff_has_confirm() {
        let r = rows(&env(&all), &[], None);
        for id in ["hibernate", "reboot", "poweroff", "logout"] {
            let (i, _) = r.iter().find(|(i, _)| i.id == id).unwrap();
            assert!(i.confirm.is_some(), "{id}");
        }
        assert!(
            r.iter()
                .find(|(i, _)| i.id == "lock")
                .unwrap()
                .0
                .confirm
                .is_none()
        );
    }

    #[test]
    fn profile_set_argv_table() {
        assert_eq!(
            profile_set_argv("power-saver"),
            ["powerprofilesctl", "set", "power-saver"]
        );
        let out = "* balanced:\n    PlatformDriver:\tplatform_profile\n\n  performance:\n    Driver:\tx\n";
        let (p, a) = parse_profiles(out);
        assert_eq!(p, ["balanced", "performance"]);
        assert_eq!(a.as_deref(), Some("balanced"));
    }

    #[test]
    fn hibernate_needs_disk_state() {
        assert!(can_hibernate("freeze mem disk\n"));
        assert!(!can_hibernate("freeze mem\n"));
        assert!(!can_hibernate(""));
        let mut e = env(&all);
        e.hibernate = false;
        assert!(!ids(&rows(&e, &[], None)).contains(&"hibernate"));
    }

    #[test]
    fn missing_tool_hides_row() {
        let none = |_: &str| false;
        assert!(rows(&env(&none), &["balanced".into()], None).is_empty());
        let no_ctl = |n: &str| n != "systemctl" && n != "powerprofilesctl";
        let r = rows(&env(&no_ctl), &["balanced".into()], None);
        assert_eq!(ids(&r), ["lock", "logout"]);
    }
}
