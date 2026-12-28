//! Reading and changing monitors: `hyprctl` on Hyprland, `wlr-randr` on every other compositor
//! with wlr-output-management (cospace, river, sway, labwc).

use super::layout::{Mode, Monitor, identity, is_panel, split_twins};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::process::Command;

/// cospace parks the screens of its agents out here.
const HIDDEN_X: i32 = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Hyprland,
    Wlr,
}

fn names_cospace(desktop: &str) -> bool {
    desktop
        .split(':')
        .any(|p| p.eq_ignore_ascii_case("cospace"))
}

pub fn is_cospace() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| names_cospace(&d))
}

/// cospace in a window inside Hyprland can inherit its variable.
fn choose(hypr: Option<&str>, desktop: Option<&str>, wayland: Option<&str>) -> Option<Backend> {
    let set = |v: Option<&str>| v.is_some_and(|s| !s.is_empty());
    if set(hypr) && !desktop.is_some_and(names_cospace) {
        Some(Backend::Hyprland)
    } else if set(wayland) {
        Some(Backend::Wlr)
    } else {
        None
    }
}

fn run(cmd: &str, args: &[String]) -> Result<String> {
    let o = Command::new(cmd).args(args).output();
    let o = match o {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!("`{cmd}` is not installed"),
        o => o.with_context(|| format!("run {cmd}"))?,
    };
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        bail!("{cmd}: {}", format!("{text}{err}").trim());
    }
    Ok(text)
}

fn words(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

impl Backend {
    pub fn detect() -> Result<Backend> {
        let var = |k| std::env::var(k).ok();
        choose(
            var("HYPRLAND_INSTANCE_SIGNATURE").as_deref(),
            var("XDG_CURRENT_DESKTOP").as_deref(),
            var("WAYLAND_DISPLAY").as_deref(),
        )
        .context("no Wayland desktop found (run this inside Hyprland, cospace, river or sway)")
    }

    pub fn list(self) -> Result<Vec<Monitor>> {
        match self {
            Backend::Hyprland => parse_hypr(&run("hyprctl", &words(&["monitors", "all", "-j"]))?),
            Backend::Wlr => parse_wlr(&run("wlr-randr", &words(&["--json"]))?),
        }
    }

    pub fn apply(self, want: &[Monitor]) -> Result<()> {
        match self {
            Backend::Wlr => {
                if want.iter().any(|m| m.mirror.is_some()) {
                    bail!("this desktop cannot mirror monitors (only Hyprland can)");
                }
                run("wlr-randr", &wlr_args(want)).map(drop)
            }
            Backend::Hyprland => {
                let lua = run("hyprctl", &["eval".into(), hypr_lua(want)]);
                let said = match &lua {
                    Ok(t) => t.trim().to_string(),
                    Err(e) => e.to_string(),
                };
                if said == "ok" {
                    return Ok(());
                }
                // A hyprland.conf, or a Hyprland from before Lua.
                if !said.contains("only supported with the lua")
                    && !said.contains("unknown request")
                {
                    bail!("Hyprland refused: {said}");
                }
                let said = run("hyprctl", &["--batch".into(), hypr_legacy(want)])?;
                if said
                    .lines()
                    .any(|l| !l.trim().is_empty() && l.trim() != "ok")
                {
                    bail!("Hyprland refused: {}", said.trim());
                }
                Ok(())
            }
        }
    }

    /// Hyprland can fail to turn a monitor on when none is left; reading its config again helps.
    pub fn rescue(self) -> Result<()> {
        match self {
            Backend::Hyprland => run("hyprctl", &words(&["reload"])).map(drop),
            Backend::Wlr => Ok(()),
        }
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default().trim()
}

fn int(v: &Value) -> i32 {
    v.as_f64().unwrap_or(0.0) as i32
}

/// The panel is "Laptop screen"; others have their make and model.
fn label(name: &str, make: &str, model: &str) -> String {
    if is_panel(name) {
        return "Laptop screen".into();
    }
    match identity(make, model, "", "") {
        l if l.is_empty() => name.to_string(),
        l => l,
    }
}

fn hypr_mode(t: &str) -> Option<Mode> {
    let (size, hz) = t.trim_end_matches("Hz").split_once('@')?;
    let (w, h) = size.split_once('x')?;
    Some(Mode {
        w: w.parse().ok()?,
        h: h.parse().ok()?,
        hz: hz.parse().ok()?,
    })
}

pub fn parse_hypr(json: &str) -> Result<Vec<Monitor>> {
    let v: Value = serde_json::from_str(json).context("parse hyprctl output")?;
    let arr = v.as_array().context("hyprctl: expected a JSON array")?;
    // The number of the other monitor as a text, or "none".
    let name_of = |id: &str| {
        let id: i64 = id.parse().ok()?;
        arr.iter()
            .find(|m| m["id"].as_i64() == Some(id))
            .map(|m| s(m, "name").to_string())
    };
    let mut out: Vec<Monitor> = arr
        .iter()
        .map(|m| {
            let name = s(m, "name");
            let modes: Vec<Mode> = m["availableModes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| hypr_mode(t.as_str()?))
                .collect();
            let (w, h) = (int(&m["width"]), int(&m["height"]));
            let now = Mode {
                w,
                h,
                hz: m["refreshRate"].as_f64().unwrap_or(0.0),
            };
            let on = m["disabled"].as_bool() != Some(true);
            Monitor {
                name: name.into(),
                id: identity(s(m, "make"), s(m, "model"), s(m, "serial"), name),
                label: label(name, s(m, "make"), s(m, "model")),
                laptop: is_panel(name),
                on,
                mode: (w > 0 && h > 0).then(|| {
                    let listed = modes.iter().find(|o| o.same(&now));
                    listed.copied().unwrap_or(now)
                }),
                modes,
                // What it says about one that is off is no choice of anybody.
                scale: if on {
                    m["scale"].as_f64().unwrap_or(1.0)
                } else {
                    0.0
                },
                x: int(&m["x"]),
                y: int(&m["y"]),
                transform: int(&m["transform"]).clamp(0, 7) as u8,
                mirror: on.then(|| name_of(s(m, "mirrorOf"))).flatten(),
            }
        })
        .filter(|m| !m.name.is_empty() && m.name != "FALLBACK")
        .collect();
    split_twins(&mut out);
    Ok(out)
}

const TRANSFORMS: [&str; 8] = [
    "normal",
    "90",
    "180",
    "270",
    "flipped",
    "flipped-90",
    "flipped-180",
    "flipped-270",
];

pub fn parse_wlr(json: &str) -> Result<Vec<Monitor>> {
    let v: Value = serde_json::from_str(json).context("parse wlr-randr output")?;
    let arr = v.as_array().context("wlr-randr: expected a JSON array")?;
    let mut out: Vec<Monitor> = arr
        .iter()
        .map(|m| {
            let name = s(m, "name");
            let list: Vec<&Value> = m["modes"].as_array().into_iter().flatten().collect();
            let mode = |v: &Value| Mode {
                w: int(&v["width"]),
                h: int(&v["height"]),
                hz: v["refresh"].as_f64().unwrap_or(0.0),
            };
            let is = |v: &Value, k: &str| v[k].as_bool() == Some(true);
            let current = list.iter().find(|v| is(v, "current")).map(|v| mode(v));
            // The preferred one first, as in Hyprland.
            let (best, rest): (Vec<&Value>, Vec<&Value>) =
                list.into_iter().partition(|v| is(v, "preferred"));
            let on = is(m, "enabled");
            Monitor {
                name: name.into(),
                id: identity(s(m, "make"), s(m, "model"), s(m, "serial"), name),
                label: label(name, s(m, "make"), s(m, "model")),
                laptop: is_panel(name),
                on,
                mode: current,
                modes: best.into_iter().chain(rest).map(mode).collect(),
                scale: if on {
                    m["scale"].as_f64().unwrap_or(1.0)
                } else {
                    0.0
                },
                x: int(&m["position"]["x"]),
                y: int(&m["position"]["y"]),
                transform: TRANSFORMS
                    .iter()
                    .position(|t| *t == s(m, "transform"))
                    .unwrap_or(0) as u8,
                mirror: None,
            }
        })
        .filter(|m| !m.name.is_empty() && !(m.on && m.x >= HIDDEN_X))
        .collect();
    split_twins(&mut out);
    Ok(out)
}

pub fn wlr_args(want: &[Monitor]) -> Vec<String> {
    let mut a = Vec::new();
    for m in want {
        a.extend(["--output".into(), m.name.clone()]);
        if !m.on {
            a.push("--off".into());
            continue;
        }
        a.push("--on".into());
        if let Some(mode) = m.mode {
            let listed = m.modes.iter().any(|o| o == &mode);
            a.push(if listed { "--mode" } else { "--custom-mode" }.into());
            a.push(if mode.hz > 0.0 {
                format!("{}x{}@{:.6}Hz", mode.w, mode.h, mode.hz)
            } else {
                format!("{}x{}", mode.w, mode.h)
            });
        }
        a.extend(["--pos".into(), format!("{},{}", m.x, m.y)]);
        a.extend([
            "--transform".into(),
            TRANSFORMS[m.transform as usize].into(),
        ]);
        a.extend(["--scale".into(), m.scale.to_string()]);
    }
    a
}

fn hypr_mode_text(m: &Monitor) -> String {
    m.mode.map_or("preferred".into(), |m| {
        if m.hz > 0.0 {
            format!("{}x{}@{:.2}", m.w, m.h, m.hz)
        } else {
            format!("{}x{}", m.w, m.h)
        }
    })
}

/// Those to turn on first: Hyprland is never without a monitor in between.
fn on_first(want: &[Monitor]) -> impl Iterator<Item = &Monitor> {
    want.iter()
        .filter(|m| m.on)
        .chain(want.iter().filter(|m| !m.on))
}

/// A Lua string. Connector names come from the kernel, still nothing may leave the quotes.
fn lua_str(t: &str) -> String {
    let clean: String = t.chars().filter(|c| !c.is_control()).collect();
    format!("\"{}\"", clean.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn hypr_lua(want: &[Monitor]) -> String {
    on_first(want)
        .map(|m| {
            let name = lua_str(&m.name);
            if !m.on {
                return format!("hl.monitor({{ output = {name}, disabled = true }})");
            }
            format!(
                "hl.monitor({{ output = {name}, disabled = false, mode = {}, position = \"{}x{}\", scale = \"{}\", transform = {}, mirror = {} }})",
                lua_str(&hypr_mode_text(m)),
                m.x,
                m.y,
                m.scale,
                m.transform,
                lua_str(m.mirror.as_deref().unwrap_or("")),
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

pub fn hypr_legacy(want: &[Monitor]) -> String {
    on_first(want)
        .map(|m| {
            // `;` separates the commands of a batch.
            let name = m.name.replace([';', ','], "");
            if !m.on {
                return format!("keyword monitor {name},disable");
            }
            let mirror = m.mirror.as_ref().map(|o| format!(",mirror,{o}"));
            format!(
                "keyword monitor {name},{},{}x{},{},transform,{}{}",
                hypr_mode_text(m),
                m.x,
                m.y,
                m.scale,
                m.transform,
                mirror.unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join(" ; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HYPR: &str = r#"[
 {"id":0,"name":"eDP-1","make":"BOE","model":"NE135","serial":"","width":2880,"height":1920,"refreshRate":120.00000,"x":2560,"y":0,"scale":2.00,"transform":0,"disabled":false,"mirrorOf":"none","availableModes":["2880x1920@120.00Hz","2880x1920@60.00Hz"]},
 {"id":1,"name":"DP-3","make":"Dell Inc.","model":"U2720Q","serial":"ABC","width":2560,"height":1440,"refreshRate":59.95100,"x":0,"y":0,"scale":1.00,"transform":1,"disabled":false,"mirrorOf":"0","availableModes":["2560x1440@59.95Hz"]},
 {"id":2,"name":"DP-4","make":"","model":"","serial":"","width":0,"height":0,"refreshRate":60.0,"x":-1,"y":-1,"scale":1.0,"transform":0,"disabled":true,"mirrorOf":"none","availableModes":["1920x1080@60.00Hz"]}]"#;

    #[test]
    fn hyprland_monitors() {
        let m = parse_hypr(HYPR).unwrap();
        assert_eq!(m[0].label, "Laptop screen");
        assert_eq!(m[0].size(), (1440, 960));
        assert_eq!(
            (m[1].id.as_str(), m[1].label.as_str()),
            ("Dell Inc. U2720Q ABC", "Dell Inc. U2720Q")
        );
        assert_eq!(m[1].mirror.as_deref(), Some("eDP-1"));
        assert_eq!(m[1].mode, Some(m[1].modes[0]));
        assert!(!m[2].on && m[2].mode.is_none() && m[2].scale == 0.0);
        assert_eq!(m[2].id, "DP-4");
        assert!(parse_hypr("{}").is_err());
    }

    #[test]
    fn hyprland_commands_in_both_config_languages() {
        let mut m = parse_hypr(HYPR).unwrap();
        m.remove(2);
        m[0].on = false;
        m[1].mirror = None;
        assert_eq!(
            hypr_lua(&m),
            "hl.monitor({ output = \"DP-3\", disabled = false, mode = \"2560x1440@59.95\", position = \"0x0\", scale = \"1\", transform = 1, mirror = \"\" }); \
             hl.monitor({ output = \"eDP-1\", disabled = true })"
        );
        assert_eq!(
            hypr_legacy(&m),
            "keyword monitor DP-3,2560x1440@59.95,0x0,1,transform,1 ; keyword monitor eDP-1,disable"
        );
        assert_eq!(lua_str("a\"b\\c\n"), "\"a\\\"b\\\\c\"");
    }

    #[test]
    fn wlr_round_trip() {
        let j = r#"[{"name":"DP-1","make":"Dell Inc.","model":"U2720Q","serial":"ABC","enabled":true,
          "modes":[{"width":1920,"height":1080,"refresh":60.0,"preferred":false,"current":false},
                   {"width":2560,"height":1440,"refresh":59.951,"preferred":true,"current":true}],
          "position":{"x":0,"y":10},"transform":"flipped-90","scale":1.25},
         {"name":"eDP-1","make":null,"model":null,"serial":null,"enabled":false,"modes":[]},
         {"name":"HEADLESS-1","enabled":true,"modes":[],"position":{"x":28000,"y":0},"scale":1.0}]"#;
        let m = parse_wlr(j).unwrap();
        assert_eq!(m.len(), 2, "agent screens are not listed");
        assert_eq!(m[0].id, "Dell Inc. U2720Q ABC");
        assert_eq!(m[0].modes[0].w, 2560);
        assert_eq!(
            wlr_args(&m).join(" "),
            "--output DP-1 --on --mode 2560x1440@59.951000Hz --pos 0,10 --transform flipped-90 --scale 1.25 --output eDP-1 --off"
        );
    }

    #[test]
    fn desktop_detection() {
        let h = Some(Backend::Hyprland);
        assert_eq!(choose(Some("x"), Some("Hyprland"), Some("wayland-1")), h);
        let w = Some(Backend::Wlr);
        assert_eq!(choose(Some("x"), Some("cospace"), Some("wayland-2")), w);
        assert_eq!(choose(None, None, Some("wayland-1")), w);
        assert_eq!(choose(None, None, None), None);
    }
}
