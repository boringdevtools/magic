//! Capture to a PNG with grim (+ slurp for regions). Pure parts: grim argv, slurp box lines,
//! matching a picked box back to its window, the output to capture.

use magic_sys::wm::{self, Client, GrimTarget, Monitor, Wm};
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Region,
    /// `pick`: slurp `-r` over the visible windows instead of the active one.
    Window {
        pick: bool,
    },
    Screen,
    All,
}

/// What grim captures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Geometry(String),
    Toplevel(String),
    Output(String),
    All,
}

/// `grim … <out>`.
pub fn grim_args(t: &Target, out: &Path) -> Vec<String> {
    let mut a: Vec<String> = match t {
        Target::Geometry(g) => vec!["-g".into(), g.clone()],
        Target::Toplevel(id) => vec!["-T".into(), id.clone()],
        Target::Output(o) => vec!["-o".into(), o.clone()],
        Target::All => vec![],
    };
    a.push(out.display().to_string());
    a
}

/// `slurp -r` input: one `x,y wxh label` line per visible window.
pub fn slurp_boxes(cs: &[Client]) -> String {
    cs.iter()
        .filter(|c| c.visible && c.w > 0 && c.h > 0)
        .map(|c| {
            let label = if c.title.is_empty() {
                &c.class
            } else {
                &c.title
            };
            format!("{} {}\n", wm::geometry(c), label.replace('\n', " "))
        })
        .collect()
}

/// The window whose box slurp printed (`x,y wxh`).
pub fn client_at<'a>(cs: &'a [Client], geometry: &str) -> Option<&'a Client> {
    let g = geometry.trim();
    cs.iter().find(|c| c.visible && wm::geometry(c) == g)
}

/// Window target: the window itself with `grim -T`, else its region.
pub fn window_target(c: &Client, grim_has_t: bool) -> Target {
    match wm::grim_target(c, grim_has_t) {
        GrimTarget::Toplevel(id) => Target::Toplevel(id),
        GrimTarget::Region { geometry, .. } => Target::Geometry(geometry),
    }
}

/// The focused output (Hyprland: the one with the cursor), else the first.
pub fn screen_output(ms: &[Monitor]) -> Option<&str> {
    ms.iter()
        .find(|m| m.focused)
        .or(ms.first())
        .map(|m| m.name.as_str())
}

/// Outcome of one capture step.
pub enum Got {
    Target(Target),
    Cancelled,
}

fn grim_has_t() -> bool {
    Command::new("grim")
        .arg("-h")
        .output()
        .map(|o| {
            wm::grim_help_has_t(&format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ))
        })
        .unwrap_or(false)
}

/// slurp's Esc: exit 1 and "selection cancelled" on stderr. Anything else failing is an error.
pub fn slurp_cancelled(code: Option<i32>, stderr: &str) -> bool {
    code == Some(1) && stderr.to_lowercase().contains("cancel")
}

/// Run slurp; `None` = cancelled (Esc).
fn slurp(args: &[&str], input: Option<&str>) -> anyhow::Result<Option<String>> {
    use std::io::Write;
    let mut child = Command::new("slurp")
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow::anyhow!("run slurp: {e} (install slurp)"))?;
    if let (Some(i), Some(mut sin)) = (input, child.stdin.take()) {
        sin.write_all(i.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    let g = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&out.stderr);
    if slurp_cancelled(out.status.code(), &err) {
        return Ok(None);
    }
    if !out.status.success() || g.is_empty() {
        anyhow::bail!("slurp failed: {}", err.trim());
    }
    Ok(Some(g))
}

/// Decide what to capture (runs slurp / the compositor as needed).
pub fn resolve(kind: Kind) -> anyhow::Result<Got> {
    let need_wm = || Wm::detect().ok_or_else(|| anyhow::anyhow!("needs Hyprland or sway"));
    Ok(match kind {
        Kind::Region => match slurp(&["-d"], None)? {
            Some(g) => Got::Target(Target::Geometry(g)),
            None => Got::Cancelled,
        },
        Kind::Window { pick: false } => {
            let wm = need_wm()?;
            let mut f = wm::Follower::new(wm, "")?;
            Got::Target(window_target(f.client()?, grim_has_t()))
        }
        Kind::Window { pick: true } => {
            let cs = need_wm()?.clients()?;
            match slurp(&["-r"], Some(&slurp_boxes(&cs)))? {
                None => Got::Cancelled,
                Some(g) => Got::Target(match client_at(&cs, &g) {
                    Some(c) => window_target(c, grim_has_t()),
                    None => {
                        eprintln!("shot: no window at {g}, capturing the region");
                        Target::Geometry(g)
                    }
                }),
            }
        }
        Kind::Screen => match Wm::detect() {
            Some(wm) => match screen_output(&wm.monitors()?) {
                Some(o) => Got::Target(Target::Output(o.into())),
                None => Got::Target(Target::All),
            },
            None => Got::Target(Target::All),
        },
        Kind::All => Got::Target(Target::All),
    })
}

/// Run grim into `out`.
pub fn grim(t: &Target, out: &Path) -> anyhow::Result<()> {
    let o = Command::new("grim")
        .args(grim_args(t, out))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| anyhow::anyhow!("run grim: {e} (install grim)"))?;
    if !o.status.success() {
        anyhow::bail!("grim failed: {}", String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: &str, title: &str, x: i32, visible: bool, top: Option<&str>) -> Client {
        Client {
            id: id.into(),
            title: title.into(),
            class: "cls".into(),
            x,
            y: 10,
            w: 100,
            h: 50,
            focused: false,
            toplevel: top.map(String::from),
            visible,
        }
    }

    fn m(name: &str, focused: bool) -> Monitor {
        Monitor {
            name: name.into(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            lw: 1,
            lh: 1,
            scale: 1.0,
            focused,
        }
    }

    #[test]
    fn grim_argv() {
        let o = Path::new("/t/a.png");
        assert_eq!(
            grim_args(&Target::Geometry("1,2 3x4".into()), o),
            ["-g", "1,2 3x4", "/t/a.png"]
        );
        assert_eq!(
            grim_args(&Target::Toplevel("ab".into()), o),
            ["-T", "ab", "/t/a.png"]
        );
        assert_eq!(
            grim_args(&Target::Output("DP-1".into()), o),
            ["-o", "DP-1", "/t/a.png"]
        );
        assert_eq!(grim_args(&Target::All, o), ["/t/a.png"]);
    }

    #[test]
    fn boxes_skip_hidden_and_match_back() {
        let cs = [
            c("1", "one", 0, true, None),
            c("2", "", 200, false, None),
            c("3", "", 400, true, None),
        ];
        assert_eq!(slurp_boxes(&cs), "0,10 100x50 one\n400,10 100x50 cls\n");
        assert_eq!(
            client_at(&cs, "400,10 100x50\n").map(|c| c.id.as_str()),
            Some("3")
        );
        assert!(client_at(&cs, "200,10 100x50").is_none());
    }

    #[test]
    fn window_prefers_toplevel() {
        let w = c("1", "t", 5, true, Some("ff"));
        assert_eq!(window_target(&w, true), Target::Toplevel("ff".into()));
        assert_eq!(
            window_target(&w, false),
            Target::Geometry("5,10 100x50".into())
        );
    }

    #[test]
    fn slurp_cancel_only_on_esc() {
        assert!(slurp_cancelled(Some(1), "selection cancelled\n"));
        assert!(!slurp_cancelled(
            Some(1),
            "compositor doesn't support wlr-layer-shell"
        ));
        assert!(!slurp_cancelled(Some(0), ""));
    }

    #[test]
    fn screen_is_focused_output() {
        assert_eq!(screen_output(&[m("A", false), m("B", true)]), Some("B"));
        assert_eq!(screen_output(&[m("A", false)]), Some("A"));
        assert_eq!(screen_output(&[]), None);
    }
}
