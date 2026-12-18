//! Picker state and keys (plan D4/D5). Pure: no IO, no UI types. The UI feeds `key`, `text`,
//! `click` and draws `visible()` / `chips()`.

use magic_sys::xdph::{Out, Pick, Win};
use palette_core::engine::rank::Ranker;
use palette_core::model::{Key, PaletteKey};
use std::path::Path;

/// Tile columns (arrow keys move by this many rows).
pub const COLS: usize = 4;
/// Long side of a preview in px.
pub const PREVIEW_PX: u32 = 480;

/// App name of a window class: lower case, last dot segment, Chrome spellings merged.
pub fn app_name(class: &str) -> String {
    let c = class.trim().to_lowercase();
    let last = c.rsplit('.').next().unwrap_or(&c);
    let last = if last.is_empty() { &c } else { last };
    match last {
        "google-chrome"
        | "google-chrome-stable"
        | "google-chrome-beta"
        | "google-chrome-unstable" => "chrome".into(),
        "" => "other".into(),
        l => l.into(),
    }
}

/// One app group: indices into the window list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub wins: Vec<usize>,
}

/// Groups by app: the focused window's app first, then by size (desc), then name. Windows
/// inside a group are sorted by title (case-insensitive), then id.
pub fn groups(wins: &[Win], focused: Option<u32>) -> Vec<Group> {
    let mut gs: Vec<Group> = Vec::new();
    for (i, w) in wins.iter().enumerate() {
        let n = app_name(&w.class);
        match gs.iter_mut().find(|g| g.name == n) {
            Some(g) => g.wins.push(i),
            None => gs.push(Group {
                name: n,
                wins: vec![i],
            }),
        }
    }
    for g in &mut gs {
        g.wins
            .sort_by_key(|&i| (wins[i].title.to_lowercase(), wins[i].id));
    }
    let fname = focused
        .and_then(|id| wins.iter().find(|w| w.id == id))
        .map(|w| app_name(&w.class));
    gs.sort_by(|a, b| {
        let fa = Some(&a.name) == fname.as_ref();
        let fb = Some(&b.name) == fname.as_ref();
        fb.cmp(&fa)
            .then(b.wins.len().cmp(&a.wins.len()))
            .then(a.name.cmp(&b.name))
    });
    gs
}

/// Which chip is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chip {
    All,
    /// Index into `Model::groups`.
    App(usize),
    Screens,
    Region,
}

/// A selectable tile, identified by window id / output name (stable across filtering).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Tile {
    Win(u32),
    Screen(String),
}

/// What a pointer click hit (the doc does the hit-test).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    /// Index into `chips()`.
    Chip(usize),
    /// Index into `visible()`.
    Tile(usize),
    Outside,
}

/// What the UI does after an input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    None,
    Redraw,
    Pick(Pick, bool),
    /// Hide, run slurp, then answer with its region.
    Region,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct Model {
    pub wins: Vec<Win>,
    pub groups: Vec<Group>,
    pub outputs: Vec<Out>,
    pub can_region: bool,
    pub filter: String,
    pub chip: Chip,
    pub sel: Option<Tile>,
    /// Restore-token flag, printed as `r`.
    pub restore: bool,
}

impl Model {
    pub fn new(wins: Vec<Win>, focused: Option<u32>, restore: bool, can_region: bool) -> Self {
        let groups = groups(&wins, focused);
        let mut m = Model {
            wins,
            groups,
            outputs: Vec::new(),
            can_region,
            filter: String::new(),
            chip: Chip::All,
            sel: None,
            restore,
        };
        m.fix_sel();
        m
    }

    /// The Screens chip fills in late (hyprctl on a thread).
    pub fn set_outputs(&mut self, outputs: Vec<Out>) {
        self.outputs = outputs;
        if self.chip == Chip::Screens && self.outputs.is_empty() {
            self.chip = Chip::All;
        }
        self.fix_sel();
    }

    /// Chip row in order: (chip, label, count). Empty Screens and unavailable Region are absent.
    pub fn chips(&self) -> Vec<(Chip, String, usize)> {
        let mut v = vec![(Chip::All, "All".to_string(), self.wins.len())];
        for (i, g) in self.groups.iter().enumerate() {
            v.push((Chip::App(i), g.name.clone(), g.wins.len()));
        }
        if !self.outputs.is_empty() {
            v.push((Chip::Screens, "Screens".into(), self.outputs.len()));
        }
        if self.can_region {
            v.push((Chip::Region, "Region".into(), 0));
        }
        v
    }

    /// Tiles shown for the chip and filter, in display order.
    pub fn visible(&self) -> Vec<Tile> {
        let mut rk = Ranker::default();
        let q = self.filter.trim();
        let ranked = |texts: Vec<String>, rk: &mut Ranker| -> Vec<Option<u32>> {
            if q.is_empty() {
                vec![Some(0); texts.len()]
            } else {
                rk.fuzzy_each(texts.iter().map(String::as_str), q)
            }
        };
        match &self.chip {
            Chip::Region => Vec::new(),
            Chip::Screens => {
                let sc = ranked(
                    self.outputs.iter().map(|o| o.name.clone()).collect(),
                    &mut rk,
                );
                self.outputs
                    .iter()
                    .zip(sc)
                    .filter(|(_, s)| s.is_some())
                    .map(|(o, _)| Tile::Screen(o.name.clone()))
                    .collect()
            }
            chip => {
                let idx: Vec<usize> = match chip {
                    Chip::App(g) => self
                        .groups
                        .get(*g)
                        .map(|g| g.wins.clone())
                        .unwrap_or_default(),
                    _ => self
                        .groups
                        .iter()
                        .flat_map(|g| g.wins.iter().copied())
                        .collect(),
                };
                let sc = ranked(
                    idx.iter()
                        .map(|&i| format!("{} {}", self.wins[i].class, self.wins[i].title))
                        .collect(),
                    &mut rk,
                );
                idx.iter()
                    .zip(sc)
                    .filter(|(_, s)| s.is_some())
                    .map(|(&i, _)| Tile::Win(self.wins[i].id))
                    .collect()
            }
        }
    }

    /// Keep the selection when still visible, else the first visible tile.
    fn fix_sel(&mut self) {
        let vis = self.visible();
        if self.sel.as_ref().is_none_or(|s| !vis.contains(s)) {
            self.sel = vis.into_iter().next();
        }
    }

    fn sel_index(&self, vis: &[Tile]) -> Option<usize> {
        self.sel
            .as_ref()
            .and_then(|s| vis.iter().position(|t| t == s))
    }

    fn pick_of(&self, t: &Tile) -> Step {
        match t {
            Tile::Win(id) => Step::Pick(Pick::Window(*id), self.restore),
            Tile::Screen(n) => Step::Pick(Pick::Screen(n.clone()), self.restore),
        }
    }

    fn pick_selected(&self) -> Step {
        if self.chip == Chip::Region {
            return Step::Region;
        }
        match &self.sel {
            Some(t) => self.pick_of(t),
            None => Step::None,
        }
    }

    fn cycle(&mut self, back: bool) {
        let chips = self.chips();
        let at = chips.iter().position(|c| c.0 == self.chip).unwrap_or(0);
        let n = chips.len();
        let next = if back { (at + n - 1) % n } else { (at + 1) % n };
        self.chip = chips[next].0.clone();
        self.fix_sel();
    }

    fn move_sel(&mut self, f: impl Fn(usize, usize) -> usize) {
        let vis = self.visible();
        if vis.is_empty() {
            return;
        }
        let at = self.sel_index(&vis).unwrap_or(0);
        self.sel = Some(vis[f(at, vis.len()).min(vis.len() - 1)].clone());
    }

    /// Typed text goes to the filter.
    pub fn text(&mut self, s: &str) -> Step {
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        if s.is_empty() {
            return Step::None;
        }
        self.filter.push_str(&s);
        if self.chip == Chip::Region {
            self.chip = Chip::All;
        }
        self.fix_sel();
        Step::Redraw
    }

    pub fn key(&mut self, k: PaletteKey) -> Step {
        let m = k.mods;
        if m.alt && !m.ctrl {
            return match k.key {
                Key::Char('r') => {
                    self.restore = !self.restore;
                    Step::Redraw
                }
                Key::Char(c @ '1'..='9') => {
                    let n = c as usize - '1' as usize;
                    match self.visible().get(n) {
                        Some(t) => self.pick_of(&t.clone()),
                        None => Step::None,
                    }
                }
                _ => Step::None,
            };
        }
        if m.ctrl || m.logo {
            return Step::None;
        }
        match k.key {
            Key::Escape => {
                if self.filter.is_empty() {
                    Step::Cancel
                } else {
                    self.filter.clear();
                    self.fix_sel();
                    Step::Redraw
                }
            }
            Key::Enter => self.pick_selected(),
            Key::Tab => {
                self.cycle(m.shift);
                Step::Redraw
            }
            Key::Backspace => {
                if self.filter.pop().is_some() {
                    self.fix_sel();
                    Step::Redraw
                } else {
                    Step::None
                }
            }
            Key::Left => {
                self.move_sel(|a, _| a.saturating_sub(1));
                Step::Redraw
            }
            Key::Right => {
                self.move_sel(|a, _| a + 1);
                Step::Redraw
            }
            Key::Up => {
                self.move_sel(|a, _| a.saturating_sub(COLS));
                Step::Redraw
            }
            Key::Down => {
                self.move_sel(|a, _| a + COLS);
                Step::Redraw
            }
            Key::Home => {
                self.move_sel(|_, _| 0);
                Step::Redraw
            }
            Key::End => {
                self.move_sel(|_, n| n - 1);
                Step::Redraw
            }
            _ => Step::None,
        }
    }

    /// Chip click filters; tile click selects, a click on the selected tile picks.
    pub fn click(&mut self, hit: Hit) -> Step {
        match hit {
            Hit::Outside => Step::Cancel,
            Hit::Chip(i) => match self.chips().get(i) {
                Some((c, _, _)) => {
                    let c = c.clone();
                    if c == Chip::Region {
                        self.chip = c;
                        return Step::Region;
                    }
                    self.chip = c;
                    self.fix_sel();
                    Step::Redraw
                }
                None => Step::None,
            },
            Hit::Tile(i) => match self.visible().get(i).cloned() {
                Some(t) if self.sel.as_ref() == Some(&t) => self.pick_of(&t),
                Some(t) => {
                    self.sel = Some(t);
                    Step::Redraw
                }
                None => Step::None,
            },
        }
    }
}

/// Scale factor for `grim -s` so the long side is about `PREVIEW_PX` (never above 1).
pub fn preview_scale(w: u32, h: u32) -> f64 {
    let long = w.max(h).max(1);
    (f64::from(PREVIEW_PX) / f64::from(long)).min(1.0)
}

/// What a preview captures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Hyprland `stableId` (`grim -T`).
    Toplevel(String),
    /// Output name (`grim -o`).
    Output(String),
}

/// grim arguments (without the program) for one preview PNG.
pub fn preview_argv(target: &Target, scale: f64, out: &Path) -> Vec<String> {
    let mut v = match target {
        Target::Toplevel(id) => vec!["-T".to_string(), id.clone()],
        Target::Output(n) => vec!["-o".to_string(), n.clone()],
    };
    let s = scale.clamp(0.01, 1.0);
    v.extend([
        "-s".into(),
        format!("{s:.3}"),
        "-t".into(),
        "png".into(),
        "-l".into(),
        "1".into(),
        out.to_string_lossy().into_owned(),
    ]);
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::model::Mods;

    fn win(id: u32, class: &str, title: &str) -> Win {
        Win {
            id,
            class: class.into(),
            title: title.into(),
            addr: None,
        }
    }
    fn out(n: &str) -> Out {
        Out {
            name: n.into(),
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        }
    }
    fn plain(k: Key) -> PaletteKey {
        PaletteKey::plain(k)
    }
    fn alt(c: char) -> PaletteKey {
        PaletteKey {
            key: Key::Char(c),
            mods: Mods {
                alt: true,
                ..Mods::default()
            },
        }
    }
    fn sample() -> Model {
        let wins = vec![
            win(1, "kitty", "zsh"),
            win(2, "google-chrome", "Meet"),
            win(3, "google-chrome", "Docs"),
            win(4, "org.gnome.Nautilus", "Home"),
            win(5, "kitty", "vim"),
        ];
        let mut m = Model::new(wins, None, true, true);
        m.set_outputs(vec![out("DP-1"), out("HDMI-A-1")]);
        m
    }
    fn ids(m: &Model) -> Vec<u32> {
        m.visible()
            .into_iter()
            .filter_map(|t| if let Tile::Win(i) = t { Some(i) } else { None })
            .collect()
    }

    #[test]
    fn app_names() {
        assert_eq!(app_name("google-chrome"), "chrome");
        assert_eq!(app_name("Google-Chrome"), "chrome");
        assert_eq!(app_name("org.gnome.Nautilus"), "nautilus");
        assert_eq!(app_name("kitty"), "kitty");
        assert_eq!(app_name(""), "other");
    }

    #[test]
    fn groups_order_size_name_focus() {
        let m = sample();
        let names: Vec<_> = m.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["chrome", "kitty", "nautilus"]); // 2,2,1; chrome < kitty
        assert_eq!(ids(&m), [3, 2, 5, 1, 4]); // titles sorted inside groups
        let g = groups(&m.wins, Some(4));
        assert_eq!(g[0].name, "nautilus");
        assert!(groups(&[], None).is_empty());
    }

    #[test]
    fn chips_and_cycling_with_empty_groups() {
        let mut m = sample();
        let n = m.chips().len();
        assert_eq!(n, 1 + 3 + 1 + 1);
        let mut seen = vec![m.chip.clone()];
        for _ in 0..n - 1 {
            assert_eq!(m.key(plain(Key::Tab)), Step::Redraw);
            seen.push(m.chip.clone());
        }
        assert_eq!(seen.last(), Some(&Chip::Region));
        m.key(plain(Key::Tab));
        assert_eq!(m.chip, Chip::All); // wraps
        let back = PaletteKey {
            key: Key::Tab,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        };
        m.key(back);
        assert_eq!(m.chip, Chip::Region);
        // no windows, no outputs, no slurp: only All, Tab is harmless
        let mut e = Model::new(vec![], None, false, false);
        assert_eq!(e.chips().len(), 1);
        e.key(plain(Key::Tab));
        assert_eq!(e.chip, Chip::All);
        assert_eq!(e.key(plain(Key::Enter)), Step::None);
        // Screens chip absent until outputs arrive
        assert!(!e.chips().iter().any(|c| c.0 == Chip::Screens));
    }

    #[test]
    fn typing_filters_and_selection_follows_identity() {
        let mut m = sample();
        assert_eq!(m.sel, Some(Tile::Win(3)));
        m.key(plain(Key::Down)); // 4 columns: 5 tiles -> index 4
        assert_eq!(m.sel, Some(Tile::Win(4)));
        assert_eq!(m.text("nau"), Step::Redraw);
        assert_eq!(ids(&m), [4]);
        assert_eq!(m.sel, Some(Tile::Win(4))); // kept
        m.key(plain(Key::Backspace));
        m.key(plain(Key::Backspace));
        m.key(plain(Key::Backspace));
        assert_eq!(ids(&m).len(), 5);
        assert_eq!(m.sel, Some(Tile::Win(4))); // still kept
        m.text("kit");
        assert_eq!(ids(&m), [5, 1]);
        assert_eq!(m.sel, Some(Tile::Win(5))); // vanished -> first
        m.text("zzzz");
        assert!(m.visible().is_empty());
        assert_eq!(m.sel, None);
        assert_eq!(m.key(plain(Key::Enter)), Step::None);
    }

    #[test]
    fn filter_matches_title_and_class() {
        let mut m = sample();
        m.text("meet");
        assert_eq!(ids(&m), [2]);
        m.key(plain(Key::Escape));
        m.text("chrome");
        assert_eq!(ids(&m).len(), 2);
    }

    #[test]
    fn escape_clears_then_cancels() {
        let mut m = sample();
        m.text("k");
        assert_eq!(m.key(plain(Key::Escape)), Step::Redraw);
        assert!(m.filter.is_empty());
        assert_eq!(m.key(plain(Key::Escape)), Step::Cancel);
    }

    #[test]
    fn arrows_clamp_and_move_by_rows() {
        let mut m = sample();
        assert_eq!(m.sel, Some(Tile::Win(3)));
        m.key(plain(Key::Left));
        assert_eq!(m.sel, Some(Tile::Win(3)));
        m.key(plain(Key::Right));
        assert_eq!(m.sel, Some(Tile::Win(2)));
        m.key(plain(Key::Down));
        assert_eq!(m.sel, Some(Tile::Win(4))); // 1+4 = 5 -> clamp to last
        m.key(plain(Key::Up));
        assert_eq!(m.sel, Some(Tile::Win(3)));
        m.key(plain(Key::End));
        assert_eq!(m.sel, Some(Tile::Win(4)));
        m.key(plain(Key::Home));
        assert_eq!(m.sel, Some(Tile::Win(3)));
    }

    #[test]
    fn enter_picks_window_screen_region() {
        let mut m = sample();
        assert_eq!(m.key(plain(Key::Enter)), Step::Pick(Pick::Window(3), true));
        let n = m.chips().len();
        for _ in 0..n - 2 {
            m.key(plain(Key::Tab));
        }
        assert_eq!(m.chip, Chip::Screens);
        assert_eq!(
            m.key(plain(Key::Enter)),
            Step::Pick(Pick::Screen("DP-1".into()), true)
        );
        m.key(plain(Key::Tab));
        assert_eq!(m.chip, Chip::Region);
        assert_eq!(m.key(plain(Key::Enter)), Step::Region);
    }

    #[test]
    fn alt_r_toggles_restore_and_alt_digit_picks() {
        let mut m = sample();
        assert_eq!(m.key(alt('r')), Step::Redraw);
        assert!(!m.restore);
        assert_eq!(m.key(plain(Key::Enter)), Step::Pick(Pick::Window(3), false));
        assert_eq!(m.key(alt('2')), Step::Pick(Pick::Window(2), false));
        assert_eq!(m.key(alt('9')), Step::None);
        m.text("kit");
        assert_eq!(m.key(alt('2')), Step::Pick(Pick::Window(1), false));
    }

    #[test]
    fn ctrl_keys_ignored_and_control_text_dropped() {
        let mut m = sample();
        let c = PaletteKey {
            key: Key::Char('c'),
            mods: Mods {
                ctrl: true,
                ..Mods::default()
            },
        };
        assert_eq!(m.key(c), Step::None);
        assert_eq!(m.text("\n"), Step::None);
        assert!(m.filter.is_empty());
    }

    #[test]
    fn typing_on_region_chip_returns_to_all() {
        let mut m = sample();
        m.key(PaletteKey {
            key: Key::Tab,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        assert_eq!(m.chip, Chip::Region);
        m.text("k");
        assert_eq!(m.chip, Chip::All);
    }

    #[test]
    fn clicks() {
        let mut m = sample();
        assert_eq!(m.click(Hit::Outside), Step::Cancel);
        assert_eq!(m.click(Hit::Chip(2)), Step::Redraw);
        assert_eq!(m.chip, Chip::App(1));
        assert_eq!(ids(&m), [5, 1]);
        assert_eq!(m.click(Hit::Tile(1)), Step::Redraw);
        assert_eq!(m.sel, Some(Tile::Win(1)));
        assert_eq!(m.click(Hit::Tile(1)), Step::Pick(Pick::Window(1), true));
        assert_eq!(m.click(Hit::Tile(9)), Step::None);
        let r = m.chips().len() - 1;
        assert_eq!(m.click(Hit::Chip(r)), Step::Region);
    }

    #[test]
    fn late_outputs_keep_selection() {
        let mut m = Model::new(vec![win(1, "a", "x"), win(2, "b", "y")], None, false, false);
        m.key(plain(Key::Right));
        assert_eq!(m.sel, Some(Tile::Win(2)));
        m.set_outputs(vec![out("DP-1")]);
        assert_eq!(m.sel, Some(Tile::Win(2)));
        assert!(m.chips().iter().any(|c| c.0 == Chip::Screens));
    }

    #[test]
    fn argv_and_scale() {
        assert!((preview_scale(1920, 1080) - 0.25).abs() < 1e-9);
        assert_eq!(preview_scale(200, 100), 1.0);
        assert!(preview_scale(0, 0) <= 1.0);
        let a = preview_argv(&Target::Toplevel("abc".into()), 0.25, Path::new("/t/1.png"));
        assert_eq!(
            a,
            [
                "-T", "abc", "-s", "0.250", "-t", "png", "-l", "1", "/t/1.png"
            ]
        );
        let b = preview_argv(&Target::Output("DP-1".into()), 2.0, Path::new("/t/o.png"));
        assert_eq!(&b[..4], ["-o", "DP-1", "-s", "1.000"]);
    }
}
