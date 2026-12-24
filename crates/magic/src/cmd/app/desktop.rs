//! Finding and focusing a window: cospace, Hyprland and sway.

use anyhow::{Context, Result, bail};
use magic_sys::wm::Wm;
use serde_json::Value;
use std::process::Command;

pub enum Desktop {
    Cospace,
    Wm(Wm),
}

/// Its handle for `focus`, and its app id.
pub type Window = (String, String);

impl Desktop {
    pub fn detect() -> Option<Desktop> {
        // First: cospace in a window of Hyprland may inherit Hyprland's variables.
        if std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d == "cospace") {
            return Some(Desktop::Cospace);
        }
        Wm::detect().map(Desktop::Wm)
    }

    pub fn windows(&self) -> Result<Vec<Window>> {
        match self {
            Desktop::Cospace => cospace_windows(&run(&["cospace", "ctl", "state", "--json"])?),
            Desktop::Wm(wm) => {
                let all = wm.clients().map_err(|e| anyhow::anyhow!("{e:#}"))?;
                Ok(all.into_iter().map(|c| (c.id, c.class)).collect())
            }
        }
    }

    /// That of the work or personal profile in use, which only cospace has.
    pub fn chrome_profile(&self) -> Option<String> {
        let Desktop::Cospace = self else {
            return None;
        };
        // Its exit code says whether something is wrong with any profile.
        let o = Command::new("cospace").args(["profile", "--json"]).output();
        active_profile(&String::from_utf8_lossy(&o.ok()?.stdout))
    }

    pub fn focus(&self, id: &str) -> Result<()> {
        match self {
            Desktop::Cospace => run(&["cospace", "ctl", "focus-window", id]).map(drop),
            Desktop::Wm(Wm::Sway) => {
                run(&["swaymsg", &format!("[con_id={id}]"), "focus"]).map(drop)
            }
            Desktop::Wm(Wm::Hypr) => {
                // A Lua config wants Lua, hyprland.conf the old words; each refuses the other.
                let lua = format!("hl.dsp.focus({{ window = \"address:{id}\" }})");
                let old = format!("address:{id}");
                if hypr(&["dispatch", &lua]).is_ok() {
                    return Ok(());
                }
                hypr(&["dispatch", "focuswindow", &old])
            }
        }
    }
}

/// `hyprctl` says `ok`, whatever its exit code.
fn hypr(args: &[&str]) -> Result<()> {
    let out = run(&[&["hyprctl"], args].concat())?;
    if out.trim() != "ok" {
        bail!("hyprctl: {}", out.trim());
    }
    Ok(())
}

fn run(argv: &[&str]) -> Result<String> {
    let o = Command::new(argv[0])
        .args(&argv[1..])
        .output()
        .with_context(|| format!("cannot run {}", argv[0]))?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        bail!(
            "{} failed: {}",
            argv[..argv.len().min(3)].join(" "),
            err.trim()
        );
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Not those on an agent's screen: the user cannot go there.
fn cospace_windows(json: &str) -> Result<Vec<Window>> {
    let v: Value = serde_json::from_str(json).context("cospace ctl state")?;
    let all = v["state"]["windows"].as_array();
    let all = all.context("cospace ctl state: no windows")?;
    let mine = all.iter().filter(|w| w["agent"].is_null());
    Ok(mine
        .filter_map(|w| Some((w["id"].to_string(), w["app_id"].as_str()?.to_owned())))
        .collect())
}

fn active_profile(json: &str) -> Option<String> {
    let v: Value = serde_json::from_str(json).ok()?;
    let mut all = v["profiles"].as_array()?.iter();
    let now = all.find(|p| p["active"] == true)?;
    now["chrome_directory"].as_str().map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cospace_windows_without_the_agents() {
        let j = r#"{"command":"ctl","state":{"windows":[
            {"id":7,"app_id":"foot"},{"id":8,"app_id":"chrome","agent":"claude"}]}}"#;
        assert_eq!(cospace_windows(j).unwrap(), [("7".into(), "foot".into())]);
        assert!(cospace_windows("{}").is_err());
    }

    #[test]
    fn the_profile_in_use() {
        let j = r#"{"profiles":[{"active":false,"chrome_directory":"Default"},
            {"active":true,"chrome_directory":"Profile 1"}]}"#;
        assert_eq!(active_profile(j).as_deref(), Some("Profile 1"));
        assert_eq!(active_profile(r#"{"profiles":[]}"#), None);
        assert_eq!(active_profile(""), None);
    }
}
