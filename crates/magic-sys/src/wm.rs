//! Compositor window lookup for the grim backend (Hyprland, sway): pure parsing and
//! matching, plus a thin cached runner around `hyprctl` / `swaymsg`.

use crate::{Context, Error, Result};
use serde_json::Value;
use std::process::Command;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub id: String,
    pub title: String,
    pub class: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub focused: bool,
    /// Hyprland `stableId` (hex): the ext-foreign-toplevel identifier for `grim -T`.
    pub toplevel: Option<String>,
    /// False when the window is not on a visible workspace (Hyprland `visible`).
    pub visible: bool,
}

/// One output. `x`/`y` are layout (logical) coordinates; `w`/`h` physical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// Logical (layout) size, rotation applied.
    pub lw: u32,
    pub lh: u32,
    pub scale: f64,
    pub focused: bool,
}

impl Monitor {
    /// Layout rect `(x, y, w, h)` in logical pixels (what the compositor's cursor uses).
    pub fn logical_rect(&self) -> (i32, i32, u32, u32) {
        (self.x, self.y, self.lw.max(1), self.lh.max(1))
    }
}

/// Bounding box `(x, y, w, h)` of all monitors' logical rects.
pub fn bounding_rect(ms: &[Monitor]) -> Option<(i32, i32, u32, u32)> {
    let rs: Vec<_> = ms.iter().map(Monitor::logical_rect).collect();
    let x0 = rs.iter().map(|r| r.0).min()?;
    let y0 = rs.iter().map(|r| r.1).min()?;
    let x1 = rs.iter().map(|r| i64::from(r.0) + i64::from(r.2)).max()?;
    let y1 = rs.iter().map(|r| i64::from(r.1) + i64::from(r.3)).max()?;
    Some((
        x0,
        y0,
        u32::try_from(x1 - i64::from(x0)).unwrap_or(1),
        u32::try_from(y1 - i64::from(y0)).unwrap_or(1),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wm {
    Hypr,
    Sway,
}

impl Wm {
    pub fn detect() -> Option<Wm> {
        let set = |k| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        if set("HYPRLAND_INSTANCE_SIGNATURE") {
            Some(Wm::Hypr)
        } else if set("SWAYSOCK") {
            Some(Wm::Sway)
        } else {
            None
        }
    }

    pub fn clients(self) -> Result<Vec<Client>> {
        match self {
            Wm::Hypr => parse_hypr_clients(&run("hyprctl", &["clients", "-j"])?),
            Wm::Sway => parse_sway_tree(&run("swaymsg", &["-t", "get_tree"])?),
        }
    }

    pub fn monitors(self) -> Result<Vec<Monitor>> {
        match self {
            Wm::Hypr => parse_hypr_monitors(&run("hyprctl", &["monitors", "-j"])?),
            Wm::Sway => parse_sway_outputs(&run("swaymsg", &["-t", "get_outputs"])?),
        }
    }

    fn active(self) -> Result<Client> {
        match self {
            Wm::Hypr => parse_hypr_clients(&format!(
                "[{}]",
                run("hyprctl", &["activewindow", "-j"])?.trim()
            ))?
            .into_iter()
            .next()
            .context("no active window"),
            Wm::Sway => self
                .clients()?
                .into_iter()
                .find(|c| c.focused)
                .context("no focused window"),
        }
    }
}

fn run(cmd: &str, args: &[&str]) -> Result<String> {
    let o = Command::new(cmd)
        .args(args)
        .output()
        .with_context(|| format!("run {cmd} (missing?)"))?;
    if !o.status.success() {
        return Err(Error::new(format!(
            "{cmd} failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

fn pair(v: &Value, k: &str) -> Option<(i64, i64)> {
    let a = v.get(k)?.as_array()?;
    Some((a.first()?.as_i64()?, a.get(1)?.as_i64()?))
}

pub fn parse_hypr_clients(json: &str) -> Result<Vec<Client>> {
    let v: Value = serde_json::from_str(json).context("parse hyprctl json")?;
    let arr = v.as_array().context("hyprctl: expected a JSON array")?;
    let mut out = Vec::new();
    for c in arr {
        if c["mapped"].as_bool() == Some(false) || c["hidden"].as_bool() == Some(true) {
            continue;
        }
        let (Some((x, y)), Some((w, h))) = (pair(c, "at"), pair(c, "size")) else {
            continue;
        };
        out.push(Client {
            id: s(c, "address"),
            title: s(c, "title"),
            class: s(c, "class"),
            x: x as i32,
            y: y as i32,
            w: w.max(0) as u32,
            h: h.max(0) as u32,
            focused: false,
            toplevel: c["stableId"]
                .as_str()
                .filter(|t| !t.is_empty())
                .map(String::from),
            visible: c["visible"].as_bool() != Some(false),
        });
    }
    Ok(out)
}

pub fn parse_hypr_monitors(json: &str) -> Result<Vec<Monitor>> {
    let v: Value = serde_json::from_str(json).context("parse hyprctl json")?;
    let arr = v.as_array().context("hyprctl: expected a JSON array")?;
    Ok(arr
        .iter()
        .filter(|m| m["disabled"].as_bool() != Some(true))
        .filter_map(|m| {
            let (mut w, mut h) = (m["width"].as_u64()? as u32, m["height"].as_u64()? as u32);
            // Odd transforms (90/270, flipped or not) swap the axes.
            if m["transform"].as_u64().unwrap_or(0) % 2 == 1 {
                std::mem::swap(&mut w, &mut h);
            }
            let scale = m["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
            let l = |v: u32| ((f64::from(v) / scale).round() as u32).max(1);
            Some(Monitor {
                name: m["name"].as_str()?.to_string(),
                x: m["x"].as_i64().unwrap_or(0) as i32,
                y: m["y"].as_i64().unwrap_or(0) as i32,
                w,
                h,
                lw: l(w),
                lh: l(h),
                scale,
                focused: m["focused"].as_bool().unwrap_or(false),
            })
        })
        .collect())
}

pub fn parse_sway_outputs(json: &str) -> Result<Vec<Monitor>> {
    let v: Value = serde_json::from_str(json).context("parse swaymsg json")?;
    let arr = v.as_array().context("swaymsg: expected a JSON array")?;
    Ok(arr
        .iter()
        .filter(|o| o["active"].as_bool() == Some(true))
        .filter_map(|o| {
            let r = o.get("rect")?;
            let scale = o["scale"].as_f64().unwrap_or(1.0);
            let phys = |mode: &str, logical: &str| {
                o["current_mode"][mode]
                    .as_u64()
                    .or_else(|| Some((r[logical].as_f64()? * scale).round() as u64))
                    .map(|v| v as u32)
            };
            let (lw, lh) = (r["width"].as_u64()? as u32, r["height"].as_u64()? as u32);
            let (mut w, mut h) = (phys("width", "width")?, phys("height", "height")?);
            // current_mode is unrotated; `rect` is already logical and rotated.
            let t = o["transform"].as_str().unwrap_or("normal");
            if t.ends_with("90") || t.ends_with("270") {
                std::mem::swap(&mut w, &mut h);
            }
            Some(Monitor {
                name: o["name"].as_str()?.to_string(),
                x: r["x"].as_i64().unwrap_or(0) as i32,
                y: r["y"].as_i64().unwrap_or(0) as i32,
                w,
                h,
                lw,
                lh,
                scale,
                focused: o["focused"].as_bool().unwrap_or(false),
            })
        })
        .collect())
}

pub fn parse_sway_tree(json: &str) -> Result<Vec<Client>> {
    let v: Value = serde_json::from_str(json).context("parse swaymsg json")?;
    let mut out = Vec::new();
    walk_sway(&v, &mut out);
    Ok(out)
}

fn walk_sway(n: &Value, out: &mut Vec<Client>) {
    let kids: Vec<&Value> = ["nodes", "floating_nodes"]
        .iter()
        .filter_map(|k| n[*k].as_array())
        .flatten()
        .collect();
    if kids.is_empty() {
        let class = n["app_id"]
            .as_str()
            .or_else(|| n["window_properties"]["class"].as_str());
        if let (Some(class), Some(r)) = (class, n.get("rect")) {
            out.push(Client {
                id: n["id"].to_string(),
                title: s(n, "name"),
                class: class.to_string(),
                x: r["x"].as_i64().unwrap_or(0) as i32,
                y: r["y"].as_i64().unwrap_or(0) as i32,
                w: r["width"].as_u64().unwrap_or(0) as u32,
                h: r["height"].as_u64().unwrap_or(0) as u32,
                focused: n["focused"].as_bool().unwrap_or(false),
                toplevel: None,
                visible: true,
            });
        }
        return;
    }
    for k in kids {
        walk_sway(k, out);
    }
}

/// Title or class contains `q` (case-insensitive). Several matches: first wins, with a
/// warning listing them. None: error listing all candidates.
pub fn pick<'a>(cs: &'a [Client], q: &str) -> Result<(&'a Client, Option<String>)> {
    let ql = q.to_lowercase();
    let m: Vec<&Client> = cs
        .iter()
        .filter(|c| c.title.to_lowercase().contains(&ql) || c.class.to_lowercase().contains(&ql))
        .collect();
    let names = |v: &[&Client]| {
        v.iter()
            .map(|c| format!("{:?} ({})", c.title, c.class))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match m.as_slice() {
        [] => Err(Error::new(format!(
            "no window matches {q:?}; candidates: {}",
            names(&cs.iter().collect::<Vec<_>>())
        ))),
        [c] => Ok((c, None)),
        many => Ok((
            many[0],
            Some(format!(
                "{} windows match {q:?}, using the first: {}",
                many.len(),
                names(many)
            )),
        )),
    }
}

/// `grim -g` region.
pub fn geometry(c: &Client) -> String {
    format!("{},{} {}x{}", c.x, c.y, c.w.max(1), c.h.max(1))
}

/// How to make grim capture a followed window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrimTarget {
    /// `grim -T <id>`: the window itself, whatever covers it.
    Toplevel(String),
    /// `grim -g <region>`: the screen area; `warn` says what is imperfect (print once).
    Region {
        geometry: String,
        warn: Option<Warn>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Warn {
    NoToplevelCapture,
    NotVisible,
}

impl Warn {
    pub fn text(self) -> &'static str {
        match self {
            Warn::NoToplevelCapture => {
                "region capture: windows covering it are captured too (grim ≥1.5 captures the window itself)"
            }
            Warn::NotVisible => {
                "the shared window is not visible (other workspace?): the region shows whatever is there"
            }
        }
    }
}

/// Choose grim's capture arguments for `c`. Input mapping is unaffected: it uses the logical
/// rect and normalized viewer coordinates, never the frame's pixel size.
pub fn grim_target(c: &Client, grim_has_t: bool) -> GrimTarget {
    match (&c.toplevel, grim_has_t, c.visible) {
        (Some(id), true, true) => GrimTarget::Toplevel(id.clone()),
        (_, _, false) => GrimTarget::Region {
            geometry: geometry(c),
            warn: Some(Warn::NotVisible),
        },
        _ => GrimTarget::Region {
            geometry: geometry(c),
            warn: Some(Warn::NoToplevelCapture),
        },
    }
}

/// Does this `grim` accept `-T`? (`grim -h` lists its options.)
pub fn grim_help_has_t(help: &str) -> bool {
    help.split_whitespace()
        .any(|w| w == "-T" || w.starts_with("-T"))
}

pub fn list_line(c: &Client) -> String {
    format!("{:>10}  {}x{}  {}  [{}]", c.id, c.w, c.h, c.title, c.class)
}

pub fn monitor_line(m: &Monitor) -> String {
    format!(
        "monitor  {}  {}x{}  @{},{}  scale {}",
        m.name, m.w, m.h, m.x, m.y, m.scale
    )
}

/// Follows one window across frames; re-reads it at most once per `ttl`.
pub struct Follower {
    wm: Wm,
    c: Client,
    at: Instant,
    ttl: Duration,
}

impl Follower {
    fn from(wm: Wm, c: Client) -> Self {
        Self {
            wm,
            c,
            at: Instant::now(),
            ttl: Duration::from_secs(1),
        }
    }

    /// Empty `q` = the active window.
    pub fn new(wm: Wm, q: &str) -> Result<Self> {
        let c = if q.is_empty() {
            wm.active()?
        } else {
            let cs = wm.clients()?;
            let (c, warn) = pick(&cs, q)?;
            if let Some(w) = warn {
                eprintln!("share: {w}");
            }
            c.clone()
        };
        Ok(Self::from(wm, c))
    }

    /// Track exactly this client (picker choice).
    pub fn by_id(wm: Wm, id: &str) -> Result<Self> {
        let c = wm
            .clients()?
            .into_iter()
            .find(|c| c.id == id)
            .context("chosen window is gone")?;
        Ok(Self::from(wm, c))
    }

    pub fn id(&self) -> &str {
        &self.c.id
    }

    /// The window, re-read when stale.
    pub fn client(&mut self) -> Result<&Client> {
        if self.at.elapsed() >= self.ttl {
            let cs = self.wm.clients()?;
            self.c = cs
                .into_iter()
                .find(|c| c.id == self.c.id)
                .context("shared window is gone")?;
            self.at = Instant::now();
        }
        Ok(&self.c)
    }
}

/// One window of a [`Workspace`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsWindow {
    pub class: String,
    pub title: String,
}

/// A workspace with its windows. `id` is Hyprland's workspace id / sway's `num` (-1 for a
/// sway workspace without a number); special/scratchpad workspaces are not listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub id: i64,
    pub name: String,
    pub windows: Vec<WsWindow>,
    pub focused: bool,
}

/// `hyprctl workspaces -j` + `clients -j` (+ `activeworkspace -j` for the focused id).
pub fn parse_hypr_workspaces(
    workspaces: &str,
    clients: &str,
    active_id: Option<i64>,
) -> Result<Vec<Workspace>> {
    let ws: Value = serde_json::from_str(workspaces).context("parse hyprctl workspaces")?;
    let cs: Value = serde_json::from_str(clients).context("parse hyprctl clients")?;
    let mut out: Vec<Workspace> = Vec::new();
    for w in ws.as_array().context("hyprctl: expected a JSON array")? {
        let Some(id) = w["id"].as_i64().filter(|i| *i > 0) else {
            continue; // special workspaces have negative ids
        };
        out.push(Workspace {
            id,
            name: s(w, "name"),
            windows: Vec::new(),
            focused: active_id == Some(id),
        });
    }
    for c in cs.as_array().context("hyprctl: expected a JSON array")? {
        if c["mapped"].as_bool() == Some(false) || c["hidden"].as_bool() == Some(true) {
            continue;
        }
        let Some(id) = c["workspace"]["id"].as_i64() else {
            continue;
        };
        if let Some(w) = out.iter_mut().find(|w| w.id == id) {
            w.windows.push(WsWindow {
                class: s(c, "class"),
                title: s(c, "title"),
            });
        }
    }
    Ok(out)
}

/// `swaymsg -t get_workspaces` + `get_tree`.
pub fn parse_sway_workspaces(workspaces: &str, tree: &str) -> Result<Vec<Workspace>> {
    let ws: Value = serde_json::from_str(workspaces).context("parse swaymsg workspaces")?;
    let tree: Value = serde_json::from_str(tree).context("parse swaymsg tree")?;
    let mut out: Vec<Workspace> = ws
        .as_array()
        .context("swaymsg: expected a JSON array")?
        .iter()
        .map(|w| Workspace {
            id: w["num"].as_i64().unwrap_or(-1),
            name: s(w, "name"),
            windows: Vec::new(),
            focused: w["focused"].as_bool().unwrap_or(false),
        })
        .collect();
    fn find(n: &Value, out: &mut Vec<Workspace>) {
        if n["type"].as_str() == Some("workspace") {
            let mut cs = Vec::new();
            walk_sway(n, &mut cs);
            if let Some(w) = out.iter_mut().find(|w| w.name == s(n, "name")) {
                w.windows = cs
                    .into_iter()
                    .map(|c| WsWindow {
                        class: c.class,
                        title: c.title,
                    })
                    .collect();
            }
            return;
        }
        for k in ["nodes", "floating_nodes"] {
            for c in n[k].as_array().into_iter().flatten() {
                find(c, out);
            }
        }
    }
    find(&tree, &mut out);
    Ok(out)
}

impl Wm {
    pub fn workspaces(self) -> Result<Vec<Workspace>> {
        match self {
            Wm::Hypr => {
                let active = run("hyprctl", &["activeworkspace", "-j"])
                    .ok()
                    .and_then(|j| serde_json::from_str::<Value>(&j).ok())
                    .and_then(|v| v["id"].as_i64());
                parse_hypr_workspaces(
                    &run("hyprctl", &["workspaces", "-j"])?,
                    &run("hyprctl", &["clients", "-j"])?,
                    active,
                )
            }
            Wm::Sway => parse_sway_workspaces(
                &run("swaymsg", &["-t", "get_workspaces"])?,
                &run("swaymsg", &["-t", "get_tree"])?,
            ),
        }
    }
}

#[cfg(test)]
mod ws_tests {
    use super::*;

    #[test]
    fn hypr_workspaces_group_clients() {
        let w = r#"[{"id":1,"name":"1"},{"id":2,"name":"2"},{"id":3,"name":"web"},{"id":-99,"name":"special:s"}]"#;
        let c = r#"[{"mapped":true,"hidden":false,"workspace":{"id":1},"class":"foot","title":"a"},
            {"mapped":true,"hidden":false,"workspace":{"id":1},"class":"fx","title":"b"},
            {"mapped":false,"hidden":false,"workspace":{"id":2},"class":"x","title":"gone"},
            {"mapped":true,"hidden":false,"workspace":{"id":-99},"class":"y","title":"sp"}]"#;
        let r = parse_hypr_workspaces(w, c, Some(3)).unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].windows.len(), 2);
        assert!(r[1].windows.is_empty());
        assert!(r[2].focused && r[2].name == "web");
    }

    #[test]
    fn sway_workspaces_from_tree() {
        let w = r#"[{"num":1,"name":"1","focused":true},{"num":2,"name":"2","focused":false}]"#;
        let t = r#"{"type":"root","nodes":[{"type":"output","name":"o","nodes":[
            {"type":"workspace","name":"1","nodes":[{"id":7,"name":"term","app_id":"foot",
            "rect":{"x":0,"y":0,"width":5,"height":5},"nodes":[],"floating_nodes":[]}],"floating_nodes":[]},
            {"type":"workspace","name":"2","nodes":[],"floating_nodes":[]}]}]}"#;
        let r = parse_sway_workspaces(w, t).unwrap();
        assert_eq!(
            r[0].windows,
            [WsWindow {
                class: "foot".into(),
                title: "term".into()
            }]
        );
        assert!(r[0].focused && r[1].windows.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HYPR: &str = r#"[
 {"address":"0xaa","stableId":"1a2b","mapped":true,"hidden":false,"at":[10,20],"size":[800,600],"title":"~ : fish","class":"kitty"},
 {"address":"0xbb","visible":false,"mapped":true,"hidden":false,"at":[-1920,0],"size":[1000,700],"title":"Mozilla Firefox","class":"firefox"},
 {"address":"0xcc","mapped":false,"hidden":false,"at":[0,0],"size":[1,1],"title":"ghost","class":"x"},
 {"address":"0xdd","mapped":true,"hidden":false,"at":[0,0],"size":[10,10],"title":"Firefox Dev","class":"firefox-dev"}
]"#;

    const SWAY: &str = r#"{"id":1,"nodes":[{"id":2,"nodes":[
 {"id":3,"name":"term","app_id":"foot","focused":true,"nodes":[],"floating_nodes":[],"rect":{"x":0,"y":30,"width":900,"height":500}},
 {"id":4,"name":"Doc","app_id":null,"window_properties":{"class":"Evince"},"nodes":[],"floating_nodes":[],"rect":{"x":900,"y":30,"width":500,"height":500}}
 ],"floating_nodes":[]}],"floating_nodes":[]}"#;

    #[test]
    fn parses_hypr_skipping_unmapped() {
        let c = parse_hypr_clients(HYPR).unwrap();
        assert_eq!(c.len(), 3);
        assert_eq!((c[1].x, c[1].y, c[1].w, c[1].h), (-1920, 0, 1000, 700));
        assert_eq!(c[0].class, "kitty");
    }

    #[test]
    fn parses_stable_id_and_visible() {
        let c = parse_hypr_clients(HYPR).unwrap();
        assert_eq!(c[0].toplevel.as_deref(), Some("1a2b"));
        assert!(c[0].visible);
        assert_eq!(c[1].toplevel, None);
        assert!(!c[1].visible);
        assert_eq!(parse_sway_tree(SWAY).unwrap()[0].toplevel, None);
    }

    #[test]
    fn grim_target_choice() {
        let c = parse_hypr_clients(HYPR).unwrap();
        assert_eq!(
            grim_target(&c[0], true),
            GrimTarget::Toplevel("1a2b".into())
        );
        assert_eq!(
            grim_target(&c[0], false),
            GrimTarget::Region {
                geometry: "10,20 800x600".into(),
                warn: Some(Warn::NoToplevelCapture)
            }
        );
        // no stableId: region (old Hyprland / sway)
        assert!(matches!(
            grim_target(&c[2], true),
            GrimTarget::Region {
                warn: Some(Warn::NoToplevelCapture),
                ..
            }
        ));
        // not visible: region with the visibility warning, even when -T exists
        let hidden = Client {
            toplevel: Some("ff".into()),
            ..c[1].clone()
        };
        assert!(matches!(
            grim_target(&hidden, true),
            GrimTarget::Region {
                warn: Some(Warn::NotVisible),
                ..
            }
        ));
        assert!(
            Warn::NoToplevelCapture
                .text()
                .contains("windows covering it")
        );
    }

    #[test]
    fn grim_help_detection() {
        assert!(grim_help_has_t(
            "Usage: grim [options...] [output-file]\n  -T <identifier>  Set the identifier"
        ));
        assert!(!grim_help_has_t(
            "  -t <format>  -g <geometry>  -o <output>"
        ));
    }

    #[test]
    fn parses_sway_leaves() {
        let c = parse_sway_tree(SWAY).unwrap();
        assert_eq!(c.len(), 2);
        assert!(c[0].focused);
        assert_eq!(c[1].class, "Evince");
        assert_eq!(geometry(&c[1]), "900,30 500x500");
    }

    #[test]
    fn picks_by_title_or_class() {
        let c = parse_hypr_clients(HYPR).unwrap();
        let (w, warn) = pick(&c, "KITTY").unwrap();
        assert_eq!(w.id, "0xaa");
        assert!(warn.is_none());
        let (w, warn) = pick(&c, "fish").unwrap();
        assert_eq!(w.id, "0xaa");
        assert!(warn.is_none());
    }

    #[test]
    fn ambiguous_warns_first_none_errors() {
        let c = parse_hypr_clients(HYPR).unwrap();
        let (w, warn) = pick(&c, "firefox").unwrap();
        assert_eq!(w.id, "0xbb");
        assert!(warn.unwrap().contains("2 windows"));
        let e = pick(&c, "zzz").unwrap_err().to_string();
        assert!(e.contains("kitty") && e.contains("Firefox Dev"));
    }

    #[test]
    fn geometry_negative_and_zero() {
        let c = parse_hypr_clients(HYPR).unwrap();
        assert_eq!(geometry(&c[1]), "-1920,0 1000x700");
        let z = Client {
            w: 0,
            h: 0,
            ..c[0].clone()
        };
        assert_eq!(geometry(&z), "10,20 1x1");
    }

    const HYPR_MON: &str = r#"[
 {"name":"DP-1","x":0,"y":0,"width":3840,"height":2160,"scale":2.0,"focused":true},
 {"name":"HDMI-A-1","x":1920,"y":-200,"width":1920,"height":1080,"scale":1.0,"focused":false},
 {"name":"rot","x":0,"y":2160,"width":1920,"height":1080,"scale":1.0,"transform":3},
 {"name":"off","x":0,"y":0,"width":10,"height":10,"scale":1.0,"disabled":true}
]"#;

    const SWAY_OUT: &str = r#"[
 {"name":"eDP-1","active":true,"focused":true,"scale":1.5,"rect":{"x":0,"y":0,"width":1280,"height":720},"current_mode":{"width":1920,"height":1080}},
 {"name":"HDMI-A-1","active":false,"rect":{"x":0,"y":0,"width":1,"height":1},"scale":1.0},
 {"name":"DP-2","active":true,"focused":false,"scale":1.0,"rect":{"x":1280,"y":0,"width":800,"height":600}}
]"#;

    #[test]
    fn parses_hypr_monitors() {
        let m = parse_hypr_monitors(HYPR_MON).unwrap();
        assert_eq!(m.len(), 3);
        // odd transform: axes swapped for display and logical size
        assert_eq!((m[2].w, m[2].h), (1080, 1920));
        assert_eq!(m[2].logical_rect(), (0, 2160, 1080, 1920));
        assert_eq!((m[0].w, m[0].h), (3840, 2160));
        assert_eq!(m[0].logical_rect(), (0, 0, 1920, 1080));
        assert!(m[0].focused && !m[1].focused);
        assert_eq!(m[1].logical_rect(), (1920, -200, 1920, 1080));
        assert!(monitor_line(&m[0]).starts_with("monitor  DP-1  3840x2160"));
    }

    #[test]
    fn parses_sway_outputs_skipping_inactive() {
        let m = parse_sway_outputs(SWAY_OUT).unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].w, m[0].h), (1920, 1080));
        assert_eq!(m[0].logical_rect(), (0, 0, 1280, 720));
        assert_eq!((m[1].w, m[1].h, m[1].x), (800, 600, 1280));
        assert!(parse_sway_outputs("{}").is_err());
    }

    #[test]
    fn sway_rect_is_taken_as_is_when_rotated() {
        let j = r#"[{"name":"R","active":true,"scale":2.0,"transform":"90",
          "rect":{"x":10,"y":20,"width":540,"height":960},"current_mode":{"width":1920,"height":1080}}]"#;
        let m = parse_sway_outputs(j).unwrap();
        assert_eq!((m[0].w, m[0].h), (1080, 1920));
        assert_eq!(m[0].logical_rect(), (10, 20, 540, 960));
    }

    #[test]
    fn bounding_box_of_monitors() {
        let m = parse_hypr_monitors(HYPR_MON).unwrap();
        assert_eq!(bounding_rect(&m), Some((0, -200, 3840, 4280)));
        assert_eq!(bounding_rect(&[]), None);
    }

    #[test]
    fn bad_json_errors() {
        assert!(parse_hypr_clients("nope").is_err());
        assert!(parse_hypr_clients("{}").is_err());
    }
}
