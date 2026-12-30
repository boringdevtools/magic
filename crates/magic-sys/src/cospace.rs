//! cospace, the desktop of its own: its state and its actions through the `cospace` program.
//! Not a [`crate::wm::Wm`]: its windows and workspaces are named and moved in another way.

use crate::{Context, Error, Result};
use serde_json::Value;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    /// `<profile>/<name>` with profiles.
    pub workspace: String,
    /// `(x, y, w, h)` on the desktop.
    pub rect: (i64, i64, i64, i64),
}

impl Window {
    /// Its title, or its program without one.
    pub fn name(&self) -> &str {
        if self.title.is_empty() {
            &self.app_id
        } else {
            &self.title
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub name: String,
    /// The monitor that shows it.
    pub output: Option<String>,
    pub focused: bool,
}

/// A `[[layout]]` of its config, and how it suits the workspace in use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    pub name: String,
    /// How many windows it has a place for.
    pub places: usize,
    /// Those of them that are not there, in words.
    pub missing: Vec<String>,
    /// All that it needs is there.
    pub fits: bool,
}

/// What the user can reach; nothing of an agent's screen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub windows: Vec<Window>,
    /// In the order of the bar: those with windows or on a monitor.
    pub workspaces: Vec<Workspace>,
    /// The window with the focus, also while the palette has the keyboard.
    pub focused: Option<u64>,
    /// `(name, x, y, w, h)` of each monitor.
    pub monitors: Vec<(String, i64, i64, i64, i64)>,
    /// All profiles, and which one is in use.
    pub profiles: Vec<(String, bool)>,
    pub presets: Vec<String>,
    /// None with an older cospace.
    pub layouts: Vec<Layout>,
}

impl State {
    pub fn focused(&self) -> Option<&Window> {
        let id = self.focused?;
        self.windows.iter().find(|w| w.id == id)
    }

    /// The monitor of the workspace in use.
    pub fn output(&self) -> Option<&str> {
        let used = self.workspaces.iter().find(|w| w.focused)?;
        used.output.as_deref()
    }

    /// On a monitor now.
    pub fn visible(&self, w: &Window) -> bool {
        let shown = |s: &&Workspace| s.name == w.workspace && s.output.is_some();
        self.workspaces.iter().any(|s| shown(&s))
    }

    /// The name of the profile in use.
    pub fn profile(&self) -> Option<&str> {
        let active = self.profiles.iter().find(|p| p.1);
        active.map(|p| p.0.as_str())
    }
}

/// First of all desktops: cospace in a window of Hyprland may inherit Hyprland's variables.
pub fn detect() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d == "cospace")
}

pub fn state() -> Result<State> {
    parse_state(&ctl(&["state", "--json"])?)
}

/// `cospace ctl <args>`: its output, or what it says went wrong.
pub fn ctl(args: &[&str]) -> Result<String> {
    let out = Command::new("cospace")
        .arg("ctl")
        .args(args)
        .output()
        .context("cannot run cospace")?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let line = err.lines().map(str::trim).find(|l| !l.is_empty());
    Err(Error::new(problem(line.unwrap_or("cospace ctl failed"))))
}

/// An older cospace does not know every action.
fn problem(line: &str) -> String {
    if line.contains("unknown action") {
        return format!("{line}. A newer cospace may know it");
    }
    line.to_string()
}

pub fn parse_state(json: &str) -> Result<State> {
    let v: Value = serde_json::from_str(json).context("parse cospace ctl state")?;
    let v = &v["state"];
    let rect = |v: &Value| {
        let n = |k: &str| v["rect"][k].as_i64().unwrap_or(0);
        (n("x"), n("y"), n("w"), n("h"))
    };
    let all = |k: &str| v[k].as_array().cloned().unwrap_or_default();
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    v["windows"]
        .as_array()
        .context("cospace ctl state: no windows")?;
    Ok(State {
        windows: all("windows")
            .iter()
            // Without a workspace it is a drop-down window that is put away.
            .filter(|w| w["agent"].is_null() && !text(w, "workspace").is_empty())
            .filter_map(|w| {
                Some(Window {
                    id: w["id"].as_u64()?,
                    title: text(w, "title"),
                    app_id: text(w, "app_id"),
                    workspace: text(w, "workspace"),
                    rect: rect(w),
                })
            })
            .collect(),
        workspaces: all("workspaces")
            .iter()
            .map(|w| Workspace {
                name: text(w, "name"),
                output: w["output"].as_str().map(Into::into),
                focused: w["focused"] == true,
            })
            .filter(|w| !w.name.starts_with("agent:"))
            .collect(),
        focused: v["focused"].as_u64(),
        monitors: all("outputs")
            .iter()
            .filter(|o| o["agent"].is_null() && o["stage"] != true)
            .map(|o| {
                let (x, y, w, h) = rect(o);
                (text(o, "name"), x, y, w, h)
            })
            .collect(),
        profiles: all("profiles")
            .iter()
            .map(|p| (text(p, "name"), p["active"] == true))
            .collect(),
        presets: all("presets")
            .iter()
            .filter_map(|p| Some(p.as_str()?.to_string()))
            .collect(),
        layouts: all("layouts")
            .iter()
            .map(|l| Layout {
                name: text(l, "name"),
                places: l["places"].as_u64().unwrap_or(0) as usize,
                missing: l["missing"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| Some(m.as_str()?.to_string()))
                    .collect(),
                fits: l["fits"] == true,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_without_what_is_the_agents() {
        let s = parse_state(
            r#"{"command":"ctl","state":{"focused":7,"mode":"",
            "windows":[
              {"id":7,"app_id":"foot","title":"~ zsh","workspace":"work/1","agent":null,"rect":{"x":5,"y":30,"w":90,"h":20}},
              {"id":8,"app_id":"foot","title":"","workspace":"work/2","agent":null},
              {"id":9,"app_id":"chrome","title":"x","workspace":"agent:claude","agent":"claude"},
              {"id":10,"app_id":"scratch","title":"x","workspace":"","agent":null}],
            "workspaces":[
              {"name":"work/1","output":"DP-1","focused":true},
              {"name":"agent:claude","output":"HEADLESS-1","focused":false}],
            "outputs":[
              {"name":"DP-1","rect":{"x":0,"y":0,"w":100,"h":50},"agent":null},
              {"name":"HEADLESS-1","rect":{"x":20000,"y":0,"w":1,"h":1},"agent":"claude"},
              {"name":"HEADLESS-2","rect":{"x":30000,"y":0,"w":1,"h":1},"agent":null,"stage":true}],
            "profiles":[{"name":"work","active":true},{"name":"home","active":false}],
            "layouts":[{"name":"review","places":2,"missing":["nvim"],"fits":false}],
            "presets":["morning"]}}"#,
        )
        .unwrap();
        let ids: Vec<u64> = s.windows.iter().map(|w| w.id).collect();
        assert_eq!(ids, [7, 8]);
        assert_eq!(s.focused().unwrap().name(), "~ zsh");
        assert_eq!(s.focused().unwrap().rect, (5, 30, 90, 20));
        assert_eq!(s.output(), Some("DP-1"));
        assert!(s.visible(&s.windows[0]) && !s.visible(&s.windows[1]));
        assert_eq!(s.windows[1].name(), "foot");
        assert_eq!(s.workspaces.len(), 1);
        assert_eq!(s.monitors, [("DP-1".to_string(), 0, 0, 100, 50)]);
        assert_eq!(s.profile(), Some("work"));
        assert_eq!(s.presets, ["morning"]);
        let review = Layout {
            name: "review".into(),
            places: 2,
            missing: vec!["nvim".into()],
            fits: false,
        };
        assert_eq!(s.layouts, [review]);
    }

    #[test]
    fn little_is_enough_but_not_nothing() {
        let s = parse_state(r#"{"state":{"windows":[]}}"#).unwrap();
        assert_eq!(s, State::default());
        assert!(parse_state("{}").is_err());
        assert!(parse_state("nope").is_err());
    }

    #[test]
    fn an_old_cospace_is_named_as_the_reason() {
        let p = problem("error: unknown action `arrange grid`; see docs/config.md for the list");
        assert!(p.ends_with("A newer cospace may know it"), "{p}");
        assert_eq!(problem("no such window"), "no such window");
    }
}
