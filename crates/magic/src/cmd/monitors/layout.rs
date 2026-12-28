//! Pure part: monitors, arrangements and what to do when the set of monitors changes.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    pub w: i32,
    pub h: i32,
    pub hz: f64,
}

impl Mode {
    /// The same mode as another program prints it (59.95 and 59.951).
    pub fn same(&self, o: &Mode) -> bool {
        self.w == o.w && self.h == o.h && (self.hz - o.hz).abs() < 0.05
    }

    /// `2560x1440` or `2560x1440@144`; no rate is the fastest one in `modes`.
    pub fn parse(s: &str, modes: &[Mode]) -> Option<Mode> {
        let (size, hz) = match s.split_once('@') {
            Some((a, b)) => {
                let b = b.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                (a, Some(b.parse::<f64>().ok()?))
            }
            None => (s, None),
        };
        let (w, h) = size.split_once(['x', 'X'])?;
        let (w, h): (i32, i32) = (w.parse().ok()?, h.parse().ok()?);
        let same = modes.iter().filter(|m| m.w == w && m.h == h);
        match hz {
            None => same.max_by(|a, b| a.hz.total_cmp(&b.hz)),
            Some(hz) => same
                .filter(|m| (m.hz - hz).abs() < 1.0)
                .min_by(|a, b| (a.hz - hz).abs().total_cmp(&(b.hz - hz).abs())),
        }
        .copied()
    }
}

impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}x{}", self.w, self.h)?;
        if self.hz > 0.0 {
            write!(f, "@{}", (self.hz * 100.0).round() / 100.0)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Monitor {
    /// The connector (`DP-3`); it can change from plug to plug, `id` does not.
    pub name: String,
    pub id: String,
    /// For people.
    pub label: String,
    pub laptop: bool,
    pub on: bool,
    pub mode: Option<Mode>,
    #[serde(skip)]
    pub modes: Vec<Mode>,
    /// 0 when unknown (off since it was plugged in).
    pub scale: f64,
    pub x: i32,
    pub y: i32,
    /// `wl_output` transform, 0 to 7.
    pub transform: u8,
    /// Connector this one repeats.
    pub mirror: Option<String>,
}

impl Monitor {
    /// Logical size.
    pub fn size(&self) -> (i32, i32) {
        let Some(m) = self.mode.or(self.modes.first().copied()) else {
            return (1920, 1080);
        };
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        let l = |v: i32| (f64::from(v) / s).round() as i32;
        if self.transform % 2 == 1 {
            (l(m.h), l(m.w))
        } else {
            (l(m.w), l(m.h))
        }
    }

    /// Takes part in the layout.
    fn placed(&self) -> bool {
        self.on && self.mirror.is_none()
    }

    fn overlaps(&self, o: &Monitor) -> bool {
        let ((aw, ah), (bw, bh)) = (self.size(), o.size());
        self.x < o.x + bw && o.x < self.x + aw && self.y < o.y + bh && o.y < self.y + ah
    }
}

/// `eDP-1` and friends.
pub fn is_panel(name: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|p| name.starts_with(p))
}

/// Make, model and serial, or the connector if the monitor tells nothing about itself.
pub fn identity(make: &str, model: &str, serial: &str, name: &str) -> String {
    let known = |s: &&str| !s.is_empty() && !s.eq_ignore_ascii_case("unknown");
    let v: Vec<&str> = [make, model, serial]
        .into_iter()
        .map(str::trim)
        .filter(known)
        .collect();
    if v.is_empty() {
        name.to_string()
    } else {
        v.join(" ")
    }
}

/// Two monitors of one kind without serial numbers: only the connector tells them apart.
pub fn split_twins(ms: &mut [Monitor]) {
    let ids: Vec<String> = ms.iter().map(|m| m.id.clone()).collect();
    for m in ms {
        if ids.iter().filter(|i| **i == m.id).count() > 1 {
            m.id = format!("{} @{}", m.id, m.name);
        }
    }
}

/// How a monitor was set when an arrangement was remembered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub on: bool,
    pub mode: Option<Mode>,
    pub scale: f64,
    pub x: i32,
    pub y: i32,
    pub transform: u8,
    /// Identity of the monitor it repeats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<String>,
}

/// Arrangements by the set of connected monitors.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    #[serde(default)]
    pub layouts: BTreeMap<String, BTreeMap<String, Place>>,
    /// How the monitors of a set line up, also after a new scale or side.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub aligns: BTreeMap<String, Align>,
}

pub fn set_key(ms: &[Monitor]) -> String {
    let mut ids: Vec<&str> = ms.iter().map(|m| m.id.as_str()).collect();
    ids.sort_unstable();
    ids.join(" + ")
}

impl Memory {
    pub fn remember(&mut self, ms: &[Monitor]) {
        let id_of = |name: &String| ms.iter().find(|m| m.name == *name).map(|m| m.id.clone());
        let places = ms.iter().map(|m| {
            let p = Place {
                on: m.on,
                mode: m.mode,
                scale: m.scale,
                x: m.x,
                y: m.y,
                transform: m.transform,
                mirror: m.mirror.as_ref().and_then(id_of),
            };
            (m.id.clone(), p)
        });
        self.layouts.insert(set_key(ms), places.collect());
    }

    pub fn forget(&mut self, ms: &[Monitor]) -> bool {
        self.aligns.remove(&set_key(ms));
        self.layouts.remove(&set_key(ms)).is_some()
    }

    pub fn knows(&self, ms: &[Monitor]) -> bool {
        self.layouts.contains_key(&set_key(ms))
    }

    pub fn align(&self, ms: &[Monitor]) -> Option<Align> {
        self.aligns.get(&set_key(ms)).copied()
    }

    /// `ms` lined up as it was chosen for this set.
    pub fn lined_up(&self, ms: Vec<Monitor>) -> Vec<Monitor> {
        match self.align(&ms) {
            Some(a) => align(&ms, a),
            None => ms,
        }
    }

    /// Another tool moved them: its places count, not the alignment.
    pub fn check_align(&mut self, ms: &[Monitor]) {
        if !self.is_lined_up(ms) {
            self.aligns.remove(&set_key(ms));
        }
    }

    pub fn is_lined_up(&self, ms: &[Monitor]) -> bool {
        let place = |v: &[Monitor]| v.iter().map(|m| (m.x, m.y)).collect::<Vec<_>>();
        place(&self.lined_up(ms.to_vec())) == place(ms)
    }

    /// The arrangement of this set. A mode the monitor no longer offers (another cable or dock)
    /// becomes its first one.
    pub fn recall(&self, ms: &[Monitor]) -> Option<Vec<Monitor>> {
        let layout = self.layouts.get(&set_key(ms))?;
        let mut out = ms.to_vec();
        for m in &mut out {
            let p = layout.get(&m.id)?;
            m.on = p.on;
            m.mode = p.mode.and_then(|want| offered(m, want)).or(m.mode);
            if p.scale > 0.0 {
                m.scale = p.scale;
            }
            (m.x, m.y, m.transform) = (p.x, p.y, p.transform);
            m.mirror = p
                .mirror
                .as_ref()
                .and_then(|id| ms.iter().find(|o| o.id == *id))
                .map(|o| o.name.clone());
        }
        out.iter().any(Monitor::placed).then_some(out)
    }

    /// Mode and scale this monitor last had in any arrangement, for one that is off.
    fn last(&self, id: &str) -> Option<&Place> {
        let mut seen = self.layouts.values().filter_map(|l| l.get(id));
        seen.find(|p| p.on && p.scale > 0.0)
    }
}

impl Memory {
    /// Off in some arrangement: it may be off now only because of that one.
    fn turned_off(&self, id: &str) -> bool {
        let mut seen = self.layouts.values().filter_map(|l| l.get(id));
        seen.any(|p| !p.on)
    }
}

fn offered(m: &Monitor, want: Mode) -> Option<Mode> {
    if m.modes.is_empty() {
        return Some(want);
    }
    let hit = m.modes.iter().find(|o| o.same(&want));
    hit.or(m.modes.first()).copied()
}

fn turn_on(m: &mut Monitor, mem: &Memory) {
    m.mirror = None;
    if m.on && m.mode.is_some() && m.scale > 0.0 {
        return;
    }
    m.on = true;
    let last = mem.last(&m.id);
    let mode = last.and_then(|p| p.mode).and_then(|w| offered(m, w));
    m.mode = mode.or(m.mode).or(m.modes.first().copied());
    if let Some(p) = last {
        (m.scale, m.transform) = (p.scale, p.transform);
    } else if m.scale <= 0.0 {
        m.scale = 1.0;
    }
}

fn turn_off(m: &mut Monitor) {
    m.on = false;
    m.mirror = None;
}

/// The top left corner of everything becomes 0,0: X11 programs need it.
fn to_origin(ms: &mut [Monitor]) {
    let on = || ms.iter().filter(|m| m.placed());
    let (Some(x), Some(y)) = (on().map(|m| m.x).min(), on().map(|m| m.y).min()) else {
        return;
    };
    for m in ms.iter_mut().filter(|m| m.placed()) {
        (m.x, m.y) = (m.x - x, m.y - y);
    }
}

fn row(ms: &mut [Monitor], order: &[usize]) {
    let mut x = 0;
    for &i in order {
        (ms[i].x, ms[i].y) = (x, 0);
        x += ms[i].size().0;
    }
}

/// Exactly these, from left to right.
pub fn use_only(ms: &[Monitor], order: &[usize], mem: &Memory) -> Vec<Monitor> {
    let mut out = ms.to_vec();
    for (i, m) in out.iter_mut().enumerate() {
        if order.contains(&i) {
            turn_on(m, mem);
        } else {
            turn_off(m);
        }
    }
    row(&mut out, order);
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

/// The laptop's panel, else the first monitor.
pub fn main_index(ms: &[Monitor]) -> usize {
    ms.iter().position(|m| m.laptop).unwrap_or(0)
}

fn others(ms: &[Monitor]) -> Vec<usize> {
    let main = main_index(ms);
    let mut v: Vec<usize> = (0..ms.len()).filter(|i| *i != main).collect();
    v.sort_by_key(|&i| (!ms[i].on, ms[i].x, ms[i].name.clone()));
    v
}

/// Where the other monitors stand now.
pub fn current_side(ms: &[Monitor]) -> Option<Side> {
    let main = ms.get(main_index(ms)).filter(|m| m.placed())?;
    let o = others(ms)
        .into_iter()
        .map(|i| &ms[i])
        .find(|m| m.placed())?;
    if main.overlaps(o) {
        return None;
    }
    Some(if o.x + o.size().0 <= main.x {
        Side::Left
    } else if o.x >= main.x + main.size().0 {
        Side::Right
    } else if o.y < main.y {
        Side::Above
    } else {
        Side::Below
    })
}

/// Which edges are level: of monitors next to each other the top or bottom ones, of those above
/// each other the left or right ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    /// The upper edges
    #[value(alias = "left")]
    Top,
    /// The middles
    #[value(alias = "centre", alias = "middle")]
    Center,
    /// The lower edges
    #[value(alias = "right")]
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Align {
    pub edge: Edge,
    /// The others are this much further down (or right) than the laptop.
    pub by: i32,
}

/// So much of an edge stays shared: the pointer must get across.
const SHARED: i32 = 200;

impl Align {
    /// Where a length starts, beside one that starts at 0.
    fn start(self, main: i32, len: i32) -> i32 {
        let at = match self.edge {
            Edge::Top => 0,
            Edge::Center => (main - len) / 2,
            Edge::Bottom => main - len,
        };
        let shared = SHARED.min(main).min(len);
        at.saturating_add(self.by)
            .clamp(shared - len, main - shared)
    }

    /// The same with an offset that moves something: beyond the limit it would do nothing.
    fn limited(self, main: i32, len: i32) -> Align {
        let level = Align { by: 0, ..self }.start(main, len);
        Align {
            by: self.start(main, len) - level,
            ..self
        }
    }
}

type Group = (Side, Vec<usize>);

/// The one that stays, and the others by the side they are on.
fn sides(ms: &[Monitor]) -> Option<(usize, Vec<Group>)> {
    let on = || (0..ms.len()).filter(|&i| ms[i].placed());
    let main = on()
        .find(|&i| ms[i].laptop)
        .or_else(|| on().min_by_key(|&i| (ms[i].x, ms[i].y)))?;
    let (m, (w, h)) = (&ms[main], ms[main].size());
    // Horizontal and vertical side, if they do not share that range.
    let where_is = |o: &Monitor| {
        let (ow, oh) = o.size();
        let side = |a: i32, al: i32, b: i32, bl: i32, before, after| {
            if b + bl <= a {
                Some(before)
            } else {
                (b >= a + al).then_some(after)
            }
        };
        (
            side(m.x, w, o.x, ow, Side::Left, Side::Right),
            side(m.y, h, o.y, oh, Side::Above, Side::Below),
        )
    };
    let others: Vec<_> = on()
        .filter(|&i| i != main)
        .map(|i| (i, where_is(&ms[i])))
        .collect();
    let mut out: Vec<Group> = Vec::new();
    for &(i, at) in &others {
        let side = match at {
            (None, None) => return None,
            (Some(s), None) | (None, Some(s)) => s,
            // Off the corner: part of a row above or below, else beside.
            (Some(x), Some(y)) => {
                let row = others.iter().any(|(_, o)| *o == (None, Some(y)));
                if row { y } else { x }
            }
        };
        match out.iter_mut().find(|(s, _)| *s == side) {
            Some((_, v)) => v.push(i),
            None => out.push((side, vec![i])),
        }
    }
    Some((main, out))
}

/// Start and length of `m` along the edge that it shares on this side.
fn along(m: &Monitor, side: Side) -> (i32, i32) {
    match side {
        Side::Left | Side::Right => (m.y, m.size().1),
        Side::Above | Side::Below => (m.x, m.size().0),
    }
}

/// Lines the others up with the laptop, without changing who is on which side.
pub fn align(ms: &[Monitor], a: Align) -> Vec<Monitor> {
    let mut out = ms.to_vec();
    let Some((main, groups)) = sides(ms) else {
        return out;
    };
    for (side, group) in groups {
        let (from, len) = along(&ms[main], side);
        let range = |i: usize| {
            let (s, l) = along(&ms[i], side);
            (s, s + l)
        };
        // Each on its own, unless they would run into each other: then all together.
        let across = match side {
            Side::Left | Side::Right => Side::Above,
            Side::Above | Side::Below => Side::Left,
        };
        let alone = group.iter().enumerate().all(|(n, &i)| {
            group[n + 1..].iter().all(|&j| {
                let ((a, al), (b, bl)) = (along(&ms[i], across), along(&ms[j], across));
                a + al <= b || b + bl <= a
            })
        });
        let parts: Vec<Vec<usize>> = if alone {
            group.iter().map(|&i| vec![i]).collect()
        } else {
            vec![group]
        };
        for part in parts {
            let start = part.iter().map(|&i| range(i).0).min().unwrap_or(0);
            let end = part.iter().map(|&i| range(i).1).max().unwrap_or(0);
            let shift = from + a.start(len, end - start) - start;
            for i in part {
                match side {
                    Side::Left | Side::Right => out[i].y += shift,
                    Side::Above | Side::Below => out[i].x += shift,
                }
            }
        }
    }
    to_origin(&mut out);
    out
}

/// The offset of `a` as far as it goes for the monitor next to the laptop, and whether they stand
/// above each other. `None`: there is nothing to line up.
pub fn fit_align(ms: &[Monitor], a: Align) -> Option<(Align, bool)> {
    let (main, groups) = sides(ms)?;
    let (side, group) = groups.first()?;
    let (_, len) = along(&ms[main], *side);
    let own = group.first().map(|&i| along(&ms[i], *side).1)?;
    let stacked = matches!(side, Side::Above | Side::Below);
    Some((a.limited(len, own), stacked))
}

/// How they stand now, measured at the upper or left edges.
pub fn measure(ms: &[Monitor]) -> Option<Align> {
    let (main, groups) = sides(ms)?;
    let (side, group) = groups.first()?;
    Some(Align {
        edge: Edge::Top,
        by: along(&ms[*group.first()?], *side).0 - along(&ms[main], *side).0,
    })
}

/// Everything on, the others on this side of the laptop.
pub fn extend(ms: &[Monitor], side: Side, mem: &Memory) -> Vec<Monitor> {
    let mut out = ms.to_vec();
    out.iter_mut().for_each(|m| turn_on(m, mem));
    let (main, rest) = (main_index(ms), others(ms));
    match side {
        Side::Right => row(&mut out, &[&[main], &rest[..]].concat()),
        Side::Left => row(&mut out, &[&rest[..], &[main]].concat()),
        Side::Above | Side::Below => {
            row(&mut out, &rest);
            let width: i32 = rest.iter().map(|&i| out[i].size().0).sum();
            let tallest = rest.iter().map(|&i| out[i].size().1).max().unwrap_or(0);
            let (w, h) = out[main].size();
            out[main].x = (width - w) / 2;
            out[main].y = if side == Side::Above { tallest } else { -h };
        }
    }
    to_origin(&mut out);
    out
}

/// All others repeat the main one.
pub fn mirror(ms: &[Monitor], mem: &Memory) -> Vec<Monitor> {
    let mut out = ms.to_vec();
    out.iter_mut().for_each(|m| turn_on(m, mem));
    let main = main_index(ms);
    let name = out[main].name.clone();
    for (i, m) in out.iter_mut().enumerate() {
        (m.x, m.y) = (0, 0);
        if i != main {
            m.mirror = Some(name.clone());
        }
    }
    out
}

pub fn switch(ms: &[Monitor], i: usize, on: bool, mem: &Memory) -> Vec<Monitor> {
    let mut out = ms.to_vec();
    if !on {
        turn_off(&mut out[i]);
        let name = out[i].name.clone();
        for m in out.iter_mut().filter(|m| m.mirror.as_ref() == Some(&name)) {
            m.on = false;
            m.mirror = None;
        }
        to_origin(&mut out);
    } else if !out[i].placed() {
        append(&mut out, i, mem);
    }
    out
}

/// Turns one on to the right of the rest.
fn append(ms: &mut [Monitor], i: usize, mem: &Memory) {
    let rest = ms.iter().enumerate().filter(|(j, m)| *j != i && m.placed());
    let edge = rest
        .map(|(_, m)| (m.x + m.size().0, m.y))
        .max_by_key(|e| e.0);
    let (x, y) = edge.unwrap_or((0, 0));
    turn_on(&mut ms[i], mem);
    (ms[i].x, ms[i].y) = (x, y);
}

/// Changes one monitor and moves those right of and below it along with its new edges.
pub fn change(ms: &[Monitor], i: usize, f: impl Fn(&mut Monitor)) -> Vec<Monitor> {
    let mut out = ms.to_vec();
    let (ow, oh) = ms[i].size();
    f(&mut out[i]);
    let (nw, nh) = out[i].size();
    let (right, bottom) = (ms[i].x + ow, ms[i].y + oh);
    for (j, m) in out.iter_mut().enumerate() {
        if j == i || !m.placed() {
            continue;
        }
        if m.x >= right {
            m.x += nw - ow;
        } else if m.y >= bottom {
            m.y += nh - oh;
        }
    }
    out
}

/// What the compositor made of `want` when it rounded a scale or mode: the neighbours follow.
pub fn adjust(want: &[Monitor], got: &[Monitor]) -> Option<Vec<Monitor>> {
    let mut out = want.to_vec();
    let mut changed = false;
    for i in 0..out.len() {
        let real = got.iter().find(|g| g.name == out[i].name && g.placed());
        let Some(real) = real.filter(|_| out[i].placed()) else {
            continue;
        };
        if real.size() != out[i].size() {
            out = change(&out, i, |m| (m.mode, m.scale) = (real.mode, real.scale));
            changed = true;
        }
    }
    changed.then_some(out)
}

/// Whether two states are the same arrangement.
pub fn matches(want: &[Monitor], got: &[Monitor]) -> bool {
    want.iter().all(|w| {
        let Some(g) = got.iter().find(|g| g.name == w.name) else {
            return false;
        };
        if !w.on || !g.on {
            return w.on == g.on;
        }
        if w.mirror != g.mirror {
            return false;
        }
        // The place and size of a mirror mean nothing.
        w.mirror.is_some()
            || ((g.x, g.y, g.transform) == (w.x, w.y, w.transform)
                && (g.scale - w.scale).abs() < 0.01
                && match (&w.mode, &g.mode) {
                    (Some(a), Some(b)) => a.same(b),
                    _ => true,
                })
    })
}

/// What a set of monitors should look like after plugging, login or a config reload. `None`
/// leaves it to the compositor.
pub fn automatic(ms: &[Monitor], mem: &Memory, lid_closed: bool) -> Option<Vec<Monitor>> {
    let recalled = mem.recall(ms);
    let known = recalled.is_some();
    let mut out = mem.lined_up(recalled.unwrap_or_else(|| ms.to_vec()));
    if !known {
        // One that the compositor's own config turned off stays off, unless all are.
        let dark = !out.iter().any(Monitor::placed);
        for i in 0..out.len() {
            if !out[i].on && (dark || mem.turned_off(&out[i].id)) {
                append(&mut out, i, mem);
            }
        }
        let on: Vec<&Monitor> = out.iter().filter(|m| m.placed()).collect();
        let clash = on
            .iter()
            .enumerate()
            .any(|(i, a)| on[i + 1..].iter().any(|b| a.overlaps(b)));
        if clash {
            out = extend(&out, Side::Right, mem);
        }
    }
    // Nobody looks at the panel of a closed laptop.
    if lid_closed {
        for i in 0..out.len() {
            let rest = out.iter().enumerate().any(|(j, m)| j != i && m.placed());
            if out[i].laptop && !ms[i].on && out[i].on && rest {
                out = switch(&out, i, false, mem);
            }
        }
    }
    (!matches(&out, ms)).then_some(out)
}

/// By connector, `laptop`, or a part of the label.
pub fn find(ms: &[Monitor], q: &str) -> Result<usize, String> {
    if let Some(i) = ms.iter().position(|m| m.name.eq_ignore_ascii_case(q)) {
        return Ok(i);
    }
    let ql = q.to_lowercase();
    let hits: Vec<usize> = (0..ms.len())
        .filter(|&i| {
            (ms[i].laptop && ql == "laptop")
                || ms[i].label.to_lowercase().contains(&ql)
                || ms[i].id.to_lowercase().contains(&ql)
        })
        .collect();
    let list = |v: &[usize]| {
        v.iter()
            .map(|&i| format!("{} ({})", ms[i].name, ms[i].label))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match hits[..] {
        [i] => Ok(i),
        [] => Err(format!(
            "no monitor {q:?}; connected: {}",
            list(&(0..ms.len()).collect::<Vec<_>>())
        )),
        _ => Err(format!("{q:?} fits several monitors: {}", list(&hits))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(w: i32, h: i32, hz: f64) -> Mode {
        Mode { w, h, hz }
    }

    fn mon(name: &str, w: i32, h: i32, x: i32) -> Monitor {
        let m = mode(w, h, 60.0);
        Monitor {
            name: name.into(),
            id: format!("id {name}"),
            label: format!("Label {name}"),
            laptop: is_panel(name),
            on: true,
            mode: Some(m),
            modes: vec![m, mode(w, h, 144.0), mode(1280, 720, 60.0)],
            scale: 1.0,
            x,
            y: 0,
            transform: 0,
            mirror: None,
        }
    }

    /// Laptop at the right of a monitor, as in Adam's config.
    fn desk() -> Vec<Monitor> {
        vec![mon("eDP-1", 1920, 1200, 2560), mon("DP-3", 2560, 1440, 0)]
    }

    fn at(ms: &[Monitor], n: &str) -> (bool, i32, i32) {
        let m = ms.iter().find(|m| m.name == n).unwrap();
        (m.on, m.x, m.y)
    }

    #[test]
    fn modes_are_found_by_size_and_rate() {
        let v = [
            mode(2560, 1440, 59.95),
            mode(2560, 1440, 143.97),
            mode(1920, 1080, 60.0),
        ];
        let p = |s| Mode::parse(s, &v);
        assert_eq!(p("2560x1440"), Some(v[1]));
        assert_eq!(p("2560x1440@60"), Some(v[0]));
        assert_eq!(p("2560x1440@144Hz"), Some(v[1]));
        assert_eq!(p("2560x1440@75"), None);
        assert_eq!(p("800x600"), None);
        assert_eq!(p("big"), None);
        assert_eq!(v[1].to_string(), "2560x1440@143.97");
        assert_eq!(mode(1280, 720, 0.0).to_string(), "1280x720");
    }

    #[test]
    fn extend_on_every_side() {
        let (d, m) = (desk(), Memory::default());
        let r = extend(&d, Side::Right, &m);
        assert_eq!(
            (at(&r, "eDP-1"), at(&r, "DP-3")),
            ((true, 0, 0), (true, 1920, 0))
        );
        let l = extend(&d, Side::Left, &m);
        assert_eq!(l, d);
        let a = extend(&d, Side::Above, &m);
        assert_eq!(
            (at(&a, "eDP-1"), at(&a, "DP-3")),
            ((true, 320, 1440), (true, 0, 0))
        );
        let b = extend(&d, Side::Below, &m);
        assert_eq!(
            (at(&b, "eDP-1"), at(&b, "DP-3")),
            ((true, 320, 0), (true, 0, 1200))
        );
        for (side, ms) in [
            (Side::Right, r),
            (Side::Left, l),
            (Side::Above, a),
            (Side::Below, b),
        ] {
            assert_eq!(current_side(&ms), Some(side));
        }
    }

    fn aligned(ms: &[Monitor], edge: Edge, by: i32) -> Vec<Monitor> {
        align(ms, Align { edge, by })
    }

    #[test]
    fn monitors_next_to_each_other_line_up() {
        let d = desk(); // 1200 high at the right of 1440
        let y = |edge, by| {
            let r = aligned(&d, edge, by);
            assert_eq!((r[0].x, r[1].x), (2560, 0));
            (r[0].y, r[1].y)
        };
        assert_eq!(y(Edge::Top, 0), (0, 0));
        assert_eq!(y(Edge::Center, 0), (120, 0));
        assert_eq!(y(Edge::Bottom, 0), (240, 0));
        // The monitor stands higher on the desk.
        assert_eq!(y(Edge::Bottom, -100), (340, 0));
        assert_eq!(y(Edge::Top, 50), (0, 50));
        // The pointer can still get across.
        assert_eq!(y(Edge::Top, -9000), (1240, 0));
        let a = Align {
            edge: Edge::Top,
            by: -9000,
        };
        assert_eq!(fit_align(&d, a).unwrap().0.by, -1240);
        let c = aligned(&d, Edge::Center, 10);
        assert_eq!(aligned(&c, Edge::Center, 10), c);
        assert_eq!(measure(&c).unwrap().by, -110);
        assert_eq!(fit_align(&d[..1], a), None);
        assert_eq!(aligned(&d[..1], Edge::Center, 9)[0].y, 0);
    }

    #[test]
    fn monitors_above_each_other_line_up() {
        let mem = Memory::default();
        let d = extend(&desk(), Side::Above, &mem);
        let r = aligned(&d, Edge::Bottom, 0);
        assert_eq!(
            (at(&r, "eDP-1"), at(&r, "DP-3")),
            ((true, 640, 1440), (true, 0, 0))
        );
        assert!(
            fit_align(
                &d,
                Align {
                    edge: Edge::Top,
                    by: 0
                }
            )
            .unwrap()
            .1
        );
        // Two of them stay side by side.
        let mut three = desk();
        three.push(mon("DP-4", 1920, 1080, 4480));
        let r = aligned(&extend(&three, Side::Above, &mem), Edge::Top, 0);
        assert_eq!([r[0].x, r[1].x, r[2].x], [0, 0, 2560]);
        // In a row each one lines up by itself.
        let r = aligned(&extend(&three, Side::Left, &mem), Edge::Bottom, 0);
        assert_eq!([r[0].y, r[1].y, r[2].y], [240, 0, 360]);
    }

    #[test]
    fn an_alignment_is_kept() {
        let mut mem = Memory::default();
        let d = desk();
        mem.aligns.insert(
            set_key(&d),
            Align {
                edge: Edge::Center,
                by: 0,
            },
        );
        let c = mem.lined_up(d.clone());
        mem.remember(&c);
        let text = serde_json::to_string(&mem).unwrap();
        let mut mem: Memory = serde_json::from_str(&text).unwrap();
        // The desktop put them back at one height.
        assert_eq!(automatic(&d, &mem, false).unwrap(), c);
        assert_eq!(automatic(&c, &mem, false), None);
        // Another scale, another side: still the middles.
        let r = mem.lined_up(change(&c, 0, |m| m.scale = 1.5));
        assert_eq!(at(&r, "eDP-1"), (true, 2560, 320));
        let r = mem.lined_up(extend(&d, Side::Right, &mem));
        assert_eq!(at(&r, "eDP-1"), (true, 0, 120));
        // Off and on again.
        let r = mem.lined_up(switch(&switch(&c, 1, false, &mem), 1, true, &mem));
        assert_eq!((r[0].y, r[1].y), (120, 0));
        mem.check_align(&c);
        assert!(mem.align(&c).is_some());
        mem.check_align(&d);
        assert_eq!(mem.align(&d), None);
    }

    #[test]
    fn use_only_turns_the_rest_off() {
        let r = use_only(&desk(), &[1], &Memory::default());
        assert_eq!(at(&r, "DP-3"), (true, 0, 0));
        assert!(!r[0].on);
    }

    #[test]
    fn one_that_was_off_gets_its_old_mode_and_scale() {
        let mut d = desk();
        d[1].scale = 1.25;
        d[1].mode = Some(mode(2560, 1440, 144.0));
        let mut mem = Memory::default();
        mem.remember(&d);
        (d[1].on, d[1].mode, d[1].scale) = (false, None, 0.0);
        let r = switch(&d, 1, true, &mem);
        assert_eq!((r[1].scale, r[1].mode.unwrap().hz), (1.25, 144.0));
        // Never seen: its first mode, unscaled.
        let r = switch(&d, 1, true, &Memory::default());
        assert_eq!((r[1].scale, r[1].mode.unwrap().hz), (1.0, 60.0));
    }

    #[test]
    fn neighbours_follow_a_new_scale() {
        let d = desk();
        let r = change(&d, 1, |m| m.scale = 2.0);
        assert_eq!(at(&r, "eDP-1").1, 1280);
        let up = extend(&d, Side::Above, &Memory::default());
        let r = change(&up, 1, |m| m.scale = 2.0);
        assert_eq!(at(&r, "eDP-1").2, 720);
        // The compositor allows only 1.6 instead of 1.7.
        let want = change(&d, 1, |m| m.scale = 1.7);
        let mut got = want.clone();
        got[1].scale = 1.6;
        assert_eq!(at(&adjust(&want, &got).unwrap(), "eDP-1").1, 1600);
        assert_eq!(adjust(&want, &want), None);
    }

    #[test]
    fn arrangements_come_back_on_another_connector() {
        let mut mem = Memory::default();
        mem.remember(&use_only(&desk(), &[1], &mem));
        let mut later = vec![mon("eDP-1", 1920, 1200, 0), mon("DP-7", 2560, 1440, 1920)];
        later[1].id = "id DP-3".into();
        let r = automatic(&later, &mem, false).unwrap();
        assert!(!r[0].on && r[1].on);
        assert_eq!(automatic(&r, &mem, false), None);
        // Unplugged: another set, and the laptop must not stay dark.
        let alone = automatic(&r[..1], &mem, false).unwrap();
        assert_eq!(at(&alone, "eDP-1"), (true, 0, 0));
        assert_eq!(automatic(&r[..1], &mem, true).unwrap(), alone);
    }

    #[test]
    fn memory_survives_json_and_lost_modes() {
        let mut d = desk();
        d[1].mode = Some(mode(2560, 1440, 144.0));
        let mut mem = Memory::default();
        mem.remember(&d);
        let text = serde_json::to_string(&mem).unwrap();
        let mem: Memory = serde_json::from_str(&text).unwrap();
        d[1].modes.remove(1);
        assert_eq!(mem.recall(&d).unwrap()[1].mode.unwrap().hz, 60.0);
        assert!(mem.knows(&d) && mem.clone().forget(&d));
    }

    #[test]
    fn unknown_sets_are_left_alone_unless_broken() {
        let mem = Memory::default();
        let d = desk();
        assert_eq!(automatic(&d, &mem, false), None);
        let mut off = d.clone();
        off[0].on = false;
        assert_eq!(automatic(&off, &mem, false), None);
        // Off because of an arrangement with another monitor.
        let mut office = off.clone();
        office[1].id = "id office".into();
        let mut used = Memory::default();
        used.remember(&office);
        let r = automatic(&off, &used, false).unwrap();
        assert_eq!(at(&r, "eDP-1"), (true, 2560, 0));
        assert_eq!(automatic(&off, &used, true), None);
        let mut same = d.clone();
        same[0].x = 100;
        assert_eq!(at(&automatic(&same, &mem, false).unwrap(), "DP-3").1, 1920);
    }

    #[test]
    fn mirrors() {
        let mem = &mut Memory::default();
        let r = mirror(&desk(), mem);
        assert_eq!(r[1].mirror.as_deref(), Some("eDP-1"));
        mem.remember(&r);
        assert_eq!(automatic(&r, mem, false), None);
        assert_eq!(automatic(&desk(), mem, false).unwrap(), r);
        let e = extend(&r, Side::Left, mem);
        assert_eq!(e[1].mirror, None);
        assert!(!switch(&r, 0, false, mem)[1].on);
    }

    #[test]
    fn twins_and_nameless_monitors() {
        assert_eq!(identity("Dell", "U27", "", "DP-1"), "Dell U27");
        assert_eq!(identity("", "Unknown", "", "DP-1"), "DP-1");
        let mut v = vec![mon("DP-1", 1, 1, 0), mon("DP-2", 1, 1, 0)];
        v[0].id = "Dell".into();
        v[1].id = "Dell".into();
        split_twins(&mut v);
        assert_eq!(v[1].id, "Dell @DP-2");
    }

    #[test]
    fn find_by_name_or_label() {
        let d = desk();
        assert_eq!(find(&d, "dp-3"), Ok(1));
        assert_eq!(find(&d, "laptop"), Ok(0));
        assert_eq!(find(&d, "label dp"), Ok(1));
        assert!(find(&d, "label").unwrap_err().contains("several"));
        assert!(find(&d, "tv").unwrap_err().contains("connected: eDP-1"));
    }
}
