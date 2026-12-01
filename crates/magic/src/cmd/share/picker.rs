//! Interactive target picker for `magic share` (ratatui on /dev/tty, same look as ee/eee).
//!
//! Keys: ↑↓ always move. Alt+C toggles control and Alt+M cycles the view (all → windows →
//! monitors/other → all), also while filtering. With an empty filter and no `/` pressed:
//! `j`/`k` move, `c` toggles control, `q` quits, `/` starts filtering and any other printable
//! character starts the filter with that character. While filtering every printable character
//! is typed (so `j k c q` are filter text); Backspace edits, Esc clears the filter (then Esc
//! quits).

use super::args::{Backend, Opts};
use super::wm::{Client, Monitor};
use crate::tui::{Palette, Screen, Tty, body_height, is_ctrl, read_key, row_line};
use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::{Line, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Window(Client),
    Monitor(Monitor),
    AllScreens,
    Portal,
}

impl Item {
    pub fn label(&self) -> String {
        match self {
            Item::Window(c) => format!("{} · {}", c.title, c.class),
            Item::Monitor(m) => format!("{} · {}x{}", m.name, m.w, m.h),
            Item::AllScreens => "All screens".into(),
            Item::Portal => "System picker (portal)".into(),
        }
    }

    fn group(&self) -> &'static str {
        match self {
            Item::Window(_) => "Windows",
            Item::Monitor(_) => "Monitors",
            Item::AllScreens | Item::Portal => "Other",
        }
    }
}

/// Windows, monitors, all screens, then the portal picker (when available).
pub fn build_items(
    clients: Vec<Client>,
    monitors: Vec<Monitor>,
    portal_available: bool,
) -> Vec<Item> {
    let mut v: Vec<Item> = clients.into_iter().map(Item::Window).collect();
    v.extend(monitors.into_iter().map(Item::Monitor));
    v.push(Item::AllScreens);
    if portal_available {
        v.push(Item::Portal);
    }
    v
}

/// Whether `magic share` should open the picker.
pub fn should_pick(o: &Opts, stdin_tty: bool, stderr_tty: bool) -> bool {
    let no_target =
        o.window.is_none() && o.output.is_none() && !o.screen && o.backend == Backend::Auto;
    o.pick || (no_target && stdin_tty && stderr_tty)
}

/// Fill `o` from a picker choice.
pub fn apply(item: &Item, control: bool, o: &mut Opts) {
    o.control = control;
    match item {
        Item::Window(c) => {
            o.backend = Backend::Grim;
            o.window = Some(c.title.clone());
            o.target_id = Some(c.id.clone());
        }
        Item::Monitor(m) => {
            o.backend = Backend::Grim;
            o.output = Some(m.name.clone());
        }
        Item::AllScreens => o.backend = Backend::Grim,
        Item::Portal => o.backend = Backend::Portal,
    }
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Continue,
    Quit,
    Choose(Item, bool),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Row {
    Header(&'static str),
    Item(usize),
}

/// Which items are listed (Alt+M cycles).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    All,
    Windows,
    /// Everything that is not a window: monitors, all screens, portal.
    Screens,
}

impl View {
    fn name(self) -> &'static str {
        match self {
            View::All => "all",
            View::Windows => "windows",
            View::Screens => "monitors",
        }
    }
}

pub struct State {
    items: Vec<Item>,
    pub query: String,
    pub filtering: bool,
    /// Position among the selectable (visible) items.
    pub sel: usize,
    pub control: bool,
    pub view: View,
    grim_reason: Option<String>,
    portal_reason: Option<String>,
    pub msg: Option<String>,
    scroll: usize,
}

impl State {
    /// `*_reason`: why control is unavailable for grim targets / the portal item.
    pub fn new(
        items: Vec<Item>,
        control: bool,
        grim_reason: Option<String>,
        portal_reason: Option<String>,
    ) -> Self {
        Self {
            items,
            query: String::new(),
            filtering: false,
            sel: 0,
            control,
            view: View::All,
            grim_reason,
            portal_reason,
            msg: None,
            scroll: 0,
        }
    }

    /// Indices of items matching the filter (case-insensitive substring of the label).
    fn matching(&self) -> Vec<usize> {
        let q = self.query.to_lowercase();
        (0..self.items.len())
            .filter(|&i| {
                let is_win = matches!(self.items[i], Item::Window(_));
                match self.view {
                    View::All => true,
                    View::Windows => is_win,
                    View::Screens => !is_win,
                }
            })
            .filter(|&i| self.items[i].label().to_lowercase().contains(&q))
            .collect()
    }

    /// Visible rows: group headers (only for non-empty groups) and items.
    pub fn rows(&self) -> Vec<Row> {
        let mut out = Vec::new();
        let mut group = "";
        for i in self.matching() {
            let g = self.items[i].group();
            if g != group {
                out.push(Row::Header(g));
                group = g;
            }
            out.push(Row::Item(i));
        }
        out
    }

    fn selectable(&self) -> Vec<usize> {
        self.matching()
    }

    pub fn selected(&self) -> Option<&Item> {
        self.selectable().get(self.sel).map(|&i| &self.items[i])
    }

    /// Why control cannot be used for the selected item (None = fine or no item).
    pub fn control_reason(&self) -> Option<&str> {
        match self.selected()? {
            Item::Portal => self.portal_reason.as_deref(),
            _ => self.grim_reason.as_deref(),
        }
    }

    fn mv(&mut self, d: isize) {
        let n = self.selectable().len();
        self.sel = self.sel.saturating_add_signed(d).min(n.saturating_sub(1));
    }

    fn typed(&mut self, c: char) {
        self.query.push(c);
        self.filtering = true;
        self.sel = 0;
        self.scroll = 0;
    }

    pub fn footer(&self) -> String {
        if let Some(m) = &self.msg {
            return format!("  {m}");
        }
        let mode = if self.control {
            "mode: CONTROL"
        } else {
            "mode: read-only"
        };
        if let (true, Some(r)) = (self.control, self.control_reason()) {
            return format!("  {mode}  control unavailable: {r}");
        }
        let view = match self.view {
            View::All => String::new(),
            v => format!("  view: {}", v.name()),
        };
        if self.filtering {
            format!(
                "  {mode}{view}  type to filter  ↑↓ move  alt+c control  alt+m view  enter share  esc clear"
            )
        } else {
            format!(
                "  {mode}{view}  ↑↓/jk move  / filter  alt+c control  alt+m all/windows/monitors  enter share  q quit"
            )
        }
    }

    fn cycle_view(&mut self) {
        self.view = match self.view {
            View::All => View::Windows,
            View::Windows => View::Screens,
            View::Screens => View::All,
        };
        self.sel = 0;
        self.scroll = 0;
    }
}

/// Pure key handling.
pub fn key(s: &mut State, k: KeyEvent) -> Outcome {
    s.msg = None;
    if is_ctrl(&k, 'c') {
        return Outcome::Quit;
    }
    match k.code {
        KeyCode::Up => s.mv(-1),
        KeyCode::Down => s.mv(1),
        KeyCode::Esc => {
            if s.filtering || !s.query.is_empty() {
                s.query.clear();
                s.filtering = false;
                s.sel = 0;
                s.scroll = 0;
            } else {
                return Outcome::Quit;
            }
        }
        KeyCode::Backspace => {
            s.query.pop();
            s.sel = 0;
            s.scroll = 0;
        }
        KeyCode::Enter => {
            let Some(item) = s.selected().cloned() else {
                return Outcome::Continue;
            };
            if s.control
                && let Some(r) = s.control_reason()
            {
                s.msg = Some(format!("control unavailable: {r}"));
                return Outcome::Continue;
            }
            return Outcome::Choose(item, s.control);
        }
        KeyCode::Char(c)
            if k.modifiers.contains(KeyModifiers::ALT)
                && !k.modifiers.contains(KeyModifiers::CONTROL) =>
        {
            match c.to_ascii_lowercase() {
                'c' => s.control = !s.control,
                'm' => s.cycle_view(),
                _ => {}
            }
        }
        KeyCode::Char(c)
            if k.modifiers == KeyModifiers::NONE || k.modifiers == KeyModifiers::SHIFT =>
        {
            if s.filtering {
                s.typed(c);
            } else {
                match c {
                    'j' => s.mv(1),
                    'k' => s.mv(-1),
                    'c' => s.control = !s.control,
                    'q' => return Outcome::Quit,
                    '/' => s.filtering = true,
                    _ => s.typed(c),
                }
            }
        }
        _ => {}
    }
    Outcome::Continue
}

/// Render the current state for a terminal of `height` rows.
pub fn screen(s: &mut State, pal: &Palette, height: u16) -> Screen {
    let rows = s.rows();
    let sel_item = s.selectable().get(s.sel).copied();
    let sel_row = rows
        .iter()
        .position(|r| *r == Row::Item(sel_item.unwrap_or(usize::MAX)));
    let h = body_height(height);
    if let Some(r) = sel_row {
        // Keep the header of the first group visible when at the top.
        let want = if r == 1 { 0 } else { r };
        if want < s.scroll {
            s.scroll = want;
        } else if r >= s.scroll + h && h > 0 {
            s.scroll = r + 1 - h;
        }
    }
    let lines: Vec<Line<'static>> = rows
        .iter()
        .skip(s.scroll)
        .take(h)
        .map(|r| match r {
            Row::Header(t) => Line::from(Span::styled(format!("  {t}"), pal.muted)),
            Row::Item(i) => row_line(
                pal,
                &format!("  {}", s.items[*i].label()),
                "",
                Some(*i) == sel_item,
            ),
        })
        .collect();
    let header = if s.filtering {
        Line::from(Span::styled(format!("  > {}", s.query), pal.bold))
    } else {
        Line::from(Span::styled("  magic share: pick what to share", pal.bold))
    };
    Screen {
        header,
        rows: lines,
        footer: s.footer(),
        cursor: s.filtering.then(|| 4 + s.query.chars().count() as u16),
    }
}

/// Run the picker on /dev/tty. `None` = cancelled.
pub fn run(mut s: State) -> Result<Option<(Item, bool)>> {
    let mut tty = Tty::open()?;
    loop {
        let (_, h) = tty.size()?;
        let pal = tty.pal;
        tty.draw(&screen(&mut s, &pal, h))?;
        let Some(k) = read_key()? else { continue };
        match key(&mut s, k) {
            Outcome::Continue => {}
            Outcome::Quit => return Ok(None),
            Outcome::Choose(i, c) => return Ok(Some((i, c))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(id: &str, title: &str, class: &str) -> Client {
        Client {
            id: id.into(),
            title: title.into(),
            class: class.into(),
            x: 0,
            y: 0,
            w: 10,
            h: 10,
            focused: false,
            toplevel: None,
            visible: true,
        }
    }

    fn mon(name: &str) -> Monitor {
        Monitor {
            name: name.into(),
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
            lw: 1920,
            lh: 1080,
            scale: 1.0,
            focused: false,
        }
    }

    fn items() -> Vec<Item> {
        build_items(
            vec![
                client("0xa", "Mozilla Firefox", "firefox"),
                client("0xb", "~ : fish", "kitty"),
            ],
            vec![mon("DP-1"), mon("HDMI-A-1")],
            true,
        )
    }

    fn state() -> State {
        State::new(items(), false, None, None)
    }

    fn press(s: &mut State, c: KeyCode) -> Outcome {
        key(s, KeyEvent::new(c, KeyModifiers::NONE))
    }

    fn typ(s: &mut State, text: &str) {
        for c in text.chars() {
            press(s, KeyCode::Char(c));
        }
    }

    #[test]
    fn items_in_group_order() {
        let i = items();
        let labels: Vec<_> = i.iter().map(Item::label).collect();
        assert_eq!(
            labels,
            [
                "Mozilla Firefox · firefox",
                "~ : fish · kitty",
                "DP-1 · 1920x1080",
                "HDMI-A-1 · 1920x1080",
                "All screens",
                "System picker (portal)"
            ]
        );
        assert_eq!(build_items(vec![], vec![], false), vec![Item::AllScreens]);
    }

    #[test]
    fn rows_have_headers() {
        let s = state();
        let r = s.rows();
        assert_eq!(r[0], Row::Header("Windows"));
        assert_eq!(r[3], Row::Header("Monitors"));
        assert_eq!(r[6], Row::Header("Other"));
        assert_eq!(r.len(), 9);
    }

    #[test]
    fn filter_hides_empty_groups() {
        let mut s = state();
        typ(&mut s, "/fire");
        assert!(s.filtering);
        assert_eq!(s.rows(), [Row::Header("Windows"), Row::Item(0)]);
        typ(&mut s, "x");
        assert!(s.rows().is_empty());
        assert_eq!(press(&mut s, KeyCode::Enter), Outcome::Continue);
        for _ in 0..5 {
            press(&mut s, KeyCode::Backspace);
        }
        typ(&mut s, "DP");
        assert_eq!(s.rows(), [Row::Header("Monitors"), Row::Item(2)]);
    }

    #[test]
    fn case_insensitive_filter() {
        let mut s = state();
        typ(&mut s, "/KITTY");
        assert_eq!(s.rows(), [Row::Header("Windows"), Row::Item(1)]);
    }

    #[test]
    fn jk_move_only_when_not_filtering() {
        let mut s = state();
        press(&mut s, KeyCode::Char('j'));
        assert_eq!(s.sel, 1);
        press(&mut s, KeyCode::Char('k'));
        assert_eq!(s.sel, 0);
        press(&mut s, KeyCode::Char('k'));
        assert_eq!(s.sel, 0);
        // other printable starts the filter, then j/k/c/q are text
        typ(&mut s, "fjkcq");
        assert!(s.filtering);
        assert_eq!(s.query, "fjkcq");
        assert!(!s.control);
        assert_eq!(s.sel, 0);
    }

    #[test]
    fn selection_skips_headers_and_clamps() {
        let mut s = state();
        for _ in 0..20 {
            press(&mut s, KeyCode::Down);
        }
        assert_eq!(s.sel, 5);
        assert_eq!(s.selected(), Some(&Item::Portal));
        press(&mut s, KeyCode::Up);
        assert_eq!(s.selected(), Some(&Item::AllScreens));
    }

    #[test]
    fn esc_clears_then_quits() {
        let mut s = state();
        typ(&mut s, "/ab");
        assert_eq!(press(&mut s, KeyCode::Esc), Outcome::Continue);
        assert!(s.query.is_empty() && !s.filtering);
        assert_eq!(press(&mut s, KeyCode::Esc), Outcome::Quit);
        let mut s = state();
        assert_eq!(press(&mut s, KeyCode::Char('q')), Outcome::Quit);
        let mut s2 = state();
        typ(&mut s2, "/q");
        assert_eq!(s2.query, "q");
        let ctrl = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(key(&mut s2, ctrl), Outcome::Quit);
        // empty filter mode: Esc leaves it
        let mut s3 = state();
        press(&mut s3, KeyCode::Char('/'));
        assert_eq!(press(&mut s3, KeyCode::Esc), Outcome::Continue);
        assert!(!s3.filtering);
    }

    #[test]
    fn c_toggles_control_and_enter_chooses() {
        let mut s = state();
        press(&mut s, KeyCode::Char('c'));
        assert!(s.control);
        assert!(s.footer().contains("mode: CONTROL"));
        match press(&mut s, KeyCode::Enter) {
            Outcome::Choose(Item::Window(c), true) => assert_eq!(c.id, "0xa"),
            o => panic!("{o:?}"),
        }
        let mut s = state();
        assert!(s.footer().contains("mode: read-only"));
        press(&mut s, KeyCode::Down);
        assert!(matches!(
            press(&mut s, KeyCode::Enter),
            Outcome::Choose(_, false)
        ));
    }

    fn alt(s: &mut State, c: char) -> Outcome {
        key(s, KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT))
    }

    #[test]
    fn alt_c_toggles_while_filtering() {
        let mut s = state();
        typ(&mut s, "/ab");
        alt(&mut s, 'c');
        assert!(s.control);
        assert_eq!(s.query, "ab");
        let k = KeyEvent::new(KeyCode::Char('C'), KeyModifiers::ALT | KeyModifiers::SHIFT);
        key(&mut s, k);
        assert!(!s.control);
        assert_eq!(s.query, "ab");
        // plain c still toggles when not filtering
        let mut s = state();
        press(&mut s, KeyCode::Char('c'));
        assert!(s.control);
    }

    #[test]
    fn alt_m_cycles_views() {
        let mut s = state();
        press(&mut s, KeyCode::Down);
        alt(&mut s, 'm');
        assert_eq!(s.view, View::Windows);
        assert_eq!(s.sel, 0);
        assert_eq!(
            s.rows(),
            [Row::Header("Windows"), Row::Item(0), Row::Item(1)]
        );
        assert!(s.footer().contains("view: windows"));
        alt(&mut s, 'm');
        assert_eq!(s.view, View::Screens);
        assert_eq!(s.selected(), Some(&Item::Monitor(mon("DP-1"))));
        assert_eq!(s.rows().len(), 6);
        assert!(s.footer().contains("view: monitors"));
        alt(&mut s, 'm');
        assert_eq!(s.view, View::All);
        assert_eq!(s.rows().len(), 9);
        assert!(!s.footer().contains("view:"));
        // while filtering, view combines with the filter
        typ(&mut s, "/DP");
        alt(&mut s, 'm');
        assert_eq!(s.query, "DP");
        assert!(s.rows().is_empty());
        alt(&mut s, 'm');
        assert_eq!(s.rows(), [Row::Header("Monitors"), Row::Item(2)]);
    }

    #[test]
    fn footer_shows_hints() {
        let mut s = state();
        let f = s.footer();
        for h in ["alt+c control", "alt+m all/windows/monitors", "enter share"] {
            assert!(f.contains(h), "{f}");
        }
        typ(&mut s, "/a");
        let f = s.footer();
        assert!(
            f.contains("alt+c control") && f.contains("alt+m view"),
            "{f}"
        );
    }

    #[test]
    fn control_unavailable_blocks_enter() {
        let mut s = State::new(items(), true, Some("needs wtype".into()), None);
        assert!(s.footer().contains("control unavailable: needs wtype"));
        assert_eq!(press(&mut s, KeyCode::Enter), Outcome::Continue);
        assert_eq!(s.msg.as_deref(), Some("control unavailable: needs wtype"));
        assert!(s.footer().contains("needs wtype"));
        // read-only still works
        press(&mut s, KeyCode::Char('c'));
        assert!(matches!(
            press(&mut s, KeyCode::Enter),
            Outcome::Choose(_, false)
        ));
        // the portal item has its own reason
        let mut s = State::new(items(), true, Some("grim".into()), None);
        for _ in 0..5 {
            press(&mut s, KeyCode::Down);
        }
        assert_eq!(s.control_reason(), None);
        assert!(matches!(
            press(&mut s, KeyCode::Enter),
            Outcome::Choose(Item::Portal, true)
        ));
    }

    #[test]
    fn should_pick_rules() {
        let o = Opts::default();
        assert!(should_pick(&o, true, true));
        assert!(!should_pick(&o, false, true));
        assert!(!should_pick(&o, true, false));
        let pick = Opts {
            pick: true,
            ..Opts::default()
        };
        assert!(should_pick(&pick, false, false));
        for o in [
            Opts {
                window: Some("x".into()),
                ..Opts::default()
            },
            Opts {
                output: Some("DP-1".into()),
                ..Opts::default()
            },
            Opts {
                screen: true,
                ..Opts::default()
            },
            Opts {
                backend: Backend::Grim,
                ..Opts::default()
            },
        ] {
            assert!(!should_pick(&o, true, true), "{o:?}");
        }
        // --control alone still picks
        let c = Opts {
            control: true,
            ..Opts::default()
        };
        assert!(should_pick(&c, true, true));
    }

    #[test]
    fn apply_maps_to_opts() {
        let mut o = Opts::default();
        apply(&Item::Window(client("0xa", "T", "c")), true, &mut o);
        assert_eq!(o.backend, Backend::Grim);
        assert_eq!(o.window.as_deref(), Some("T"));
        assert_eq!(o.target_id.as_deref(), Some("0xa"));
        assert!(o.control);
        let mut o = Opts::default();
        apply(&Item::Monitor(mon("DP-1")), false, &mut o);
        assert_eq!(o.output.as_deref(), Some("DP-1"));
        assert!(o.window.is_none());
        let mut o = Opts::default();
        apply(&Item::AllScreens, false, &mut o);
        assert_eq!(o.backend, Backend::Grim);
        assert!(o.window.is_none() && o.output.is_none());
        apply(&Item::Portal, false, &mut o);
        assert_eq!(o.backend, Backend::Portal);
    }

    #[test]
    fn renders_a_frame() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut s = state();
        press(&mut s, KeyCode::Down);
        let pal = Palette::from_env();
        let sc = screen(&mut s, &pal, 12);
        assert_eq!(sc.rows.len(), 9);
        let mut t = Terminal::new(TestBackend::new(60, 12)).unwrap();
        t.draw(|f| {
            f.render_widget(ratatui::widgets::Paragraph::new(sc.rows.clone()), f.area());
        })
        .unwrap();
        let text: String = t
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("Windows") && text.contains("DP-1 · 1920x1080"));
        // small height scrolls to keep the selection visible
        for _ in 0..5 {
            press(&mut s, KeyCode::Down);
        }
        let sc = screen(&mut s, &pal, 6);
        assert_eq!(sc.rows.len(), 3);
        assert!(
            sc.rows
                .last()
                .unwrap()
                .to_string()
                .contains("System picker")
        );
    }
}
