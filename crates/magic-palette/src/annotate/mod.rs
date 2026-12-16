//! `magic-palette annotate`: draw rects and arrows on a screenshot (docs/plans/shot-plan.md,
//! "Editor contract"). `draw` = pure pixels, this file = argv + editor state (pure: keys and
//! pointer in window px), `view` = the window frame (pure), `window` = winit + softbuffer.

pub mod draw;
pub mod view;
pub mod window;

use draw::{BAR_H, BarHit, COLORS, History, Rgba, Shape, Tool};
use image::RgbaImage;

pub const USAGE: &str = "usage: magic-palette annotate --in <png> --out <png> [--colors \"#a,#b,…(10)\"] [--color 0..9] [--tool rect|arrow] [--width px] [--action copy|save|both]";

/// Default swatches: red, orange, yellow, green, cyan, blue, purple, pink, black, white.
pub const DEFAULT_COLORS: &str =
    "#e53935,#fb8c00,#fdd835,#43a047,#00acc1,#1e88e5,#8e24aa,#d81b60,#000000,#ffffff";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Copy,
    Save,
    Both,
    Cancel,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::Copy => "copy",
            Action::Save => "save",
            Action::Both => "both",
            Action::Cancel => "cancel",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Opts {
    pub input: String,
    pub out: String,
    pub colors: Vec<Rgba>,
    pub color: usize,
    pub tool: Tool,
    pub width: f32,
    pub action: Action,
}

/// argv after `annotate`.
pub fn parse_args(args: &[String]) -> Result<Opts, String> {
    let (mut input, mut out) = (None, None);
    let mut o = Opts {
        input: String::new(),
        out: String::new(),
        colors: draw::parse_colors(DEFAULT_COLORS)?,
        color: 0,
        tool: Tool::Arrow,
        width: 4.0,
        action: Action::Copy,
    };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let v = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value"))?
            .as_str();
        match flag.as_str() {
            "--in" => input = Some(v.to_string()),
            "--out" => out = Some(v.to_string()),
            "--colors" => o.colors = draw::parse_colors(v)?,
            "--color" => {
                o.color = v
                    .parse()
                    .ok()
                    .filter(|c| *c < COLORS)
                    .ok_or_else(|| format!("--color must be 0..9, got {v}"))?
            }
            "--tool" => o.tool = Tool::parse(v).ok_or_else(|| format!("unknown tool: {v}"))?,
            "--width" => {
                o.width = v
                    .parse()
                    .ok()
                    .filter(|w: &f32| *w > 0.0 && *w <= 100.0)
                    .ok_or_else(|| format!("--width must be 1..100, got {v}"))?
            }
            "--action" => {
                o.action = match v {
                    "copy" => Action::Copy,
                    "save" => Action::Save,
                    "both" => Action::Both,
                    _ => return Err(format!("unknown action: {v}")),
                }
            }
            _ => return Err(format!("unknown flag: {flag}")),
        }
    }
    o.input = input.ok_or("--in is required")?;
    o.out = out.ok_or("--out is required")?;
    Ok(o)
}

/// A key press, already reduced to what the editor needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyIn {
    /// A character key (lowercased).
    Char(char),
    Enter,
    Esc,
}

/// Where things are in the window (physical px).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// Image → window scale (≤ 1).
    pub k: f32,
    /// Top-left of the image in the window.
    pub off: (f32, f32),
    /// Top of the color bar.
    pub bar_y: f32,
}

/// Editor state: everything but the window.
pub struct Editor {
    pub base: RgbaImage,
    pub hist: History,
    pub colors: Vec<Rgba>,
    pub color: usize,
    pub tool: Tool,
    pub width: f32,
    pub action: Action,
    /// Bumped on every history change (view cache key).
    pub generation: u64,
    /// Window size (physical px) and UI scale.
    pub win: (f32, f32),
    pub ui: f32,
    /// Drag start and current point in image px.
    drag: Option<((f32, f32), (f32, f32))>,
}

impl Editor {
    pub fn new(base: RgbaImage, o: &Opts) -> Editor {
        let win = (base.width() as f32, base.height() as f32 + BAR_H);
        Editor {
            base,
            hist: History::default(),
            colors: o.colors.clone(),
            color: o.color,
            tool: o.tool,
            width: o.width,
            action: o.action,
            generation: 0,
            win,
            ui: 1.0,
            drag: None,
        }
    }

    pub fn resize(&mut self, w: f32, h: f32, ui: f32) {
        self.win = (w, h);
        self.ui = ui;
    }

    pub fn layout(&self) -> Layout {
        let bar_y = (self.win.1 - BAR_H * self.ui).max(0.0);
        let (iw, ih) = (self.base.width(), self.base.height());
        let k = draw::fit((iw, ih), (self.win.0, bar_y));
        let off = (
            ((self.win.0 - iw as f32 * k) / 2.0).floor().max(0.0),
            ((bar_y - ih as f32 * k) / 2.0).floor().max(0.0),
        );
        Layout { k, off, bar_y }
    }

    /// A key press; `Some` = done with that action.
    pub fn key(&mut self, k: &KeyIn, ctrl: bool, shift: bool) -> Option<Action> {
        match (k, ctrl) {
            (KeyIn::Esc, _) => return Some(Action::Cancel),
            (KeyIn::Enter, _) => return Some(self.action),
            (KeyIn::Char('c'), true) => return Some(Action::Copy),
            (KeyIn::Char('s'), true) => return Some(Action::Save),
            (KeyIn::Char('z'), true) => {
                let changed = if shift {
                    self.hist.redo()
                } else {
                    self.hist.undo()
                };
                if changed {
                    self.generation += 1;
                }
            }
            (KeyIn::Char('r'), false) => self.tool = Tool::Rect,
            (KeyIn::Char('a'), false) => self.tool = Tool::Arrow,
            (KeyIn::Char(d @ '0'..='9'), false) => {
                let i = (*d as usize - '0' as usize + 9) % 10;
                if i < self.colors.len() {
                    self.color = i;
                }
            }
            _ => {}
        }
        None
    }

    fn to_image(&self, x: f32, y: f32) -> (f32, f32) {
        let l = self.layout();
        let c = |v: f32, max: u32| v.clamp(0.0, max as f32);
        (
            c((x - l.off.0) / l.k, self.base.width()),
            c((y - l.off.1) / l.k, self.base.height()),
        )
    }

    /// Left button down at window `(x, y)`.
    /// `Some` = a Copy/Save button was clicked (same as Ctrl+C / Ctrl+S).
    pub fn press(&mut self, x: f32, y: f32) -> Option<Action> {
        let l = self.layout();
        if y >= l.bar_y {
            match draw::bar_hit(self.win.0, self.colors.len(), self.ui, x, y - l.bar_y) {
                Some(BarHit::Color(i)) => self.color = i,
                Some(BarHit::Tool(t)) => self.tool = t,
                Some(BarHit::Copy) => return Some(Action::Copy),
                Some(BarHit::Save) => return Some(Action::Save),
                None => {}
            }
            return None;
        }
        let p = self.to_image(x, y);
        self.drag = Some((p, p));
        None
    }

    /// Pointer moved; `true` = a drag is in progress (redraw).
    pub fn motion(&mut self, x: f32, y: f32) -> bool {
        let p = self.to_image(x, y);
        match &mut self.drag {
            Some((_, b)) => {
                *b = p;
                true
            }
            None => false,
        }
    }

    /// Left button up: commit the dragged shape.
    pub fn release(&mut self, x: f32, y: f32) {
        self.motion(x, y);
        if let Some(s) = self.preview()
            && !s.is_trivial()
        {
            self.hist.push(s);
            self.generation += 1;
        }
        self.drag = None;
    }

    /// The shape being dragged (image px).
    pub fn preview(&self) -> Option<Shape> {
        self.drag.map(|(a, b)| Shape {
            tool: self.tool,
            a,
            b,
            color: self.colors[self.color],
            width: self.width,
        })
    }

    /// The annotated image at full resolution.
    pub fn output(&self) -> RgbaImage {
        draw::render(&self.base, self.hist.shapes())
    }

    /// The stdout line for `a`.
    pub fn json(&self, a: Action) -> String {
        serde_json::json!({"action": a.name(), "color": self.color, "tool": self.tool.name()})
            .to_string()
    }
}

/// Run the editor; exit code (0 also on cancel, 1 error).
pub fn run(args: &[String]) -> i32 {
    let o = match parse_args(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("magic-palette annotate: {e}\n{USAGE}");
            return 1;
        }
    };
    match window::run(&o) {
        Ok((a, ed)) => {
            if a != Action::Cancel
                && let Err(e) = ed
                    .output()
                    .save_with_format(&o.out, image::ImageFormat::Png)
            {
                eprintln!("magic-palette annotate: write {}: {e}", o.out);
                return 1;
            }
            println!("{}", ed.json(a));
            0
        }
        Err(e) => {
            eprintln!("magic-palette annotate: {e:#}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    fn editor(w: u32, h: u32) -> Editor {
        let o = parse_args(&args("--in a --out b")).unwrap();
        Editor::new(RgbaImage::new(w, h), &o)
    }

    #[test]
    fn args_defaults_and_errors() {
        let o = parse_args(&args("--in a.png --out b.png")).unwrap();
        assert_eq!(
            (o.color, o.tool, o.width, o.action),
            (0, Tool::Arrow, 4.0, Action::Copy)
        );
        assert_eq!(o.colors.len(), 10);
        let o = parse_args(&args(
            "--in a --out b --color 9 --tool rect --width 6 --action both --colors #000,#111,#222,#333,#444,#555,#666,#777,#888,#999",
        ))
        .unwrap();
        assert_eq!(
            (o.color, o.tool, o.width, o.action),
            (9, Tool::Rect, 6.0, Action::Both)
        );
        assert_eq!(o.colors[1], [0x11, 0x11, 0x11, 255]);
        for (bad, msg) in [
            ("--out b", "--in"),
            ("--in a", "--out"),
            ("--in a --out b --color 10", "0..9"),
            ("--in a --out b --tool pen", "pen"),
            ("--in a --out b --action print", "print"),
            ("--in a --out b --width 0", "width"),
            ("--in a --out b --x 1", "--x"),
            ("--in a --out", "value"),
        ] {
            assert!(parse_args(&args(bad)).unwrap_err().contains(msg), "{bad}");
        }
    }

    #[test]
    fn keys_per_contract() {
        let mut e = editor(100, 100);
        e.key(&KeyIn::Char('r'), false, false);
        assert_eq!(e.tool, Tool::Rect);
        e.key(&KeyIn::Char('a'), false, false);
        assert_eq!(e.tool, Tool::Arrow);
        e.key(&KeyIn::Char('3'), false, false);
        assert_eq!(e.color, 2);
        e.key(&KeyIn::Char('0'), false, false);
        assert_eq!(e.color, 9);
        e.key(&KeyIn::Char('1'), false, false);
        assert_eq!(e.color, 0);
        assert_eq!(e.key(&KeyIn::Enter, false, false), Some(Action::Copy));
        assert_eq!(e.key(&KeyIn::Esc, false, false), Some(Action::Cancel));
        assert_eq!(e.key(&KeyIn::Char('c'), true, false), Some(Action::Copy));
        assert_eq!(e.key(&KeyIn::Char('s'), true, false), Some(Action::Save));
        // Ctrl+R is not the rect tool.
        e.key(&KeyIn::Char('r'), true, false);
        assert_eq!(e.tool, Tool::Arrow);
        e.action = Action::Both;
        assert_eq!(e.key(&KeyIn::Enter, false, false), Some(Action::Both));
    }

    #[test]
    fn drag_draws_undo_redo() {
        let mut e = editor(200, 100);
        e.resize(200.0, 100.0 + BAR_H, 1.0);
        e.press(10.0, 10.0);
        assert!(e.motion(50.0, 40.0));
        assert_eq!(e.preview().unwrap().b, (50.0, 40.0));
        e.release(60.0, 50.0);
        assert_eq!(e.hist.shapes().len(), 1);
        assert_eq!(e.hist.shapes()[0].a, (10.0, 10.0));
        assert_eq!(e.hist.shapes()[0].b, (60.0, 50.0));
        assert!(e.preview().is_none() && !e.motion(1.0, 1.0));
        // A click is no shape.
        e.press(5.0, 5.0);
        e.release(5.0, 5.0);
        assert_eq!(e.hist.shapes().len(), 1);
        let g = e.generation;
        e.key(&KeyIn::Char('z'), true, false);
        assert!(e.hist.shapes().is_empty() && e.generation > g);
        e.key(&KeyIn::Char('z'), true, true);
        assert_eq!(e.hist.shapes().len(), 1);
        assert_ne!(e.output(), e.base);
    }

    #[test]
    fn scaled_window_maps_to_full_resolution() {
        // 400x200 image in a 200 px wide window: k = 0.5.
        let mut e = editor(400, 200);
        e.resize(200.0, 100.0 + BAR_H, 1.0);
        let l = e.layout();
        assert_eq!((l.k, l.off, l.bar_y), (0.5, (0.0, 0.0), 100.0));
        e.press(10.0, 10.0);
        e.release(300.0, 90.0); // beyond the image: clamped
        assert_eq!(e.hist.shapes()[0].a, (20.0, 20.0));
        assert_eq!(e.hist.shapes()[0].b, (400.0, 180.0));
        assert_eq!(e.output().dimensions(), (400, 200));
    }

    #[test]
    fn bar_click_picks_color_and_tool() {
        let mut e = editor(800, 300);
        e.resize(800.0, 300.0 + BAR_H, 1.0);
        let cells = draw::bar_layout(800.0, 10, 1.0);
        let at = |i: usize| (cells[i].1[0] + 3.0, 300.0 + cells[i].1[1] + 3.0);
        let (x, y) = at(4);
        e.press(x, y);
        e.release(x, y);
        assert_eq!(e.color, 4);
        let (x, y) = at(10);
        e.press(x, y);
        assert_eq!(e.tool, Tool::Rect);
        assert!(e.hist.shapes().is_empty());
        let (x, y) = at(12);
        assert_eq!(e.press(x, y), Some(Action::Copy));
        let (x, y) = at(13);
        assert_eq!(e.press(x, y), Some(Action::Save));
    }

    #[test]
    fn json_line() {
        let mut e = editor(10, 10);
        e.color = 3;
        e.tool = Tool::Rect;
        assert_eq!(
            e.json(Action::Save),
            r#"{"action":"save","color":3,"tool":"rect"}"#
        );
        assert_eq!(
            e.json(Action::Cancel),
            r#"{"action":"cancel","color":3,"tool":"rect"}"#
        );
    }
}
