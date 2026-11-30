//! Compositor window lookup for the grim backend (Hyprland, sway): pure parsing and
//! matching, plus a thin cached runner around `hyprctl` / `swaymsg`.

use anyhow::{Context, Result, bail};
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
        bail!(
            "{cmd} failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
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
        });
    }
    Ok(out)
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
        [] => bail!(
            "no window matches {q:?}; candidates: {}",
            names(&cs.iter().collect::<Vec<_>>())
        ),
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

pub fn list_line(c: &Client) -> String {
    format!("{:>10}  {}x{}  {}  [{}]", c.id, c.w, c.h, c.title, c.class)
}

/// Follows one window across frames; re-reads geometry at most once per `ttl`.
pub struct Follower {
    wm: Wm,
    id: String,
    geo: String,
    at: Instant,
    ttl: Duration,
}

impl Follower {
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
        Ok(Self {
            wm,
            geo: geometry(&c),
            id: c.id,
            at: Instant::now(),
            ttl: Duration::from_secs(1),
        })
    }

    pub fn geometry(&mut self) -> Result<&str> {
        if self.at.elapsed() >= self.ttl {
            let cs = self.wm.clients()?;
            let c = cs
                .iter()
                .find(|c| c.id == self.id)
                .context("shared window is gone")?;
            self.geo = geometry(c);
            self.at = Instant::now();
        }
        Ok(&self.geo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HYPR: &str = r#"[
 {"address":"0xaa","mapped":true,"hidden":false,"at":[10,20],"size":[800,600],"title":"~ : fish","class":"kitty"},
 {"address":"0xbb","mapped":true,"hidden":false,"at":[-1920,0],"size":[1000,700],"title":"Mozilla Firefox","class":"firefox"},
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

    #[test]
    fn bad_json_errors() {
        assert!(parse_hypr_clients("nope").is_err());
        assert!(parse_hypr_clients("{}").is_err());
    }
}
