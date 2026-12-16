//! Pure drawing for `magic-palette annotate`: colors, shapes (rect outline, arrow) blended onto
//! an RGBA image with a 1 px coverage ramp, arrow head geometry, undo/redo, the color bar layout
//! and its hit test, and the fit of the image into the window. No window, no IO.

use image::RgbaImage;

/// Straight (not premultiplied) RGBA.
pub type Rgba = [u8; 4];

/// Number of swatches the contract asks for (`--colors`, keys `1`..`9`, `0`).
pub const COLORS: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Rect,
    Arrow,
}

impl Tool {
    pub fn parse(s: &str) -> Option<Tool> {
        match s {
            "rect" => Some(Tool::Rect),
            "arrow" => Some(Tool::Arrow),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Tool::Rect => "rect",
            Tool::Arrow => "arrow",
        }
    }
}

/// `#rgb`, `#rrggbb` or `#rrggbbaa`.
pub fn parse_color(s: &str) -> Option<Rgba> {
    let h = s.strip_prefix('#')?;
    if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    match h.len() {
        3 => {
            let d = |i: usize| u8::from_str_radix(&h[i..=i], 16).ok().map(|v| v * 17);
            Some([d(0)?, d(1)?, d(2)?, 255])
        }
        6 => Some([byte(0)?, byte(2)?, byte(4)?, 255]),
        8 => Some([byte(0)?, byte(2)?, byte(4)?, byte(6)?]),
        _ => None,
    }
}

/// Exactly [`COLORS`] comma-separated colors.
pub fn parse_colors(s: &str) -> Result<Vec<Rgba>, String> {
    let v = s
        .split(',')
        .map(|c| parse_color(c.trim()).ok_or_else(|| format!("bad color: {}", c.trim())))
        .collect::<Result<Vec<_>, _>>()?;
    if v.len() != COLORS {
        return Err(format!("--colors needs {COLORS} colors, got {}", v.len()));
    }
    Ok(v)
}

/// One shape in image pixels: drag start `a`, drag end `b` (the arrow tip).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub tool: Tool,
    pub a: (f32, f32),
    pub b: (f32, f32),
    pub color: Rgba,
    pub width: f32,
}

impl Shape {
    /// The shape mapped by `p * k + off` (image → view).
    pub fn mapped(&self, k: f32, off: (f32, f32)) -> Shape {
        let m = |p: (f32, f32)| (p.0 * k + off.0, p.1 * k + off.1);
        Shape {
            a: m(self.a),
            b: m(self.b),
            width: self.width * k,
            ..*self
        }
    }
    /// A click without a drag (shorter than 2 px) draws nothing.
    pub fn is_trivial(&self) -> bool {
        (self.b.0 - self.a.0).hypot(self.b.1 - self.a.1) < 2.0
    }
}

/// Arrow head triangle `[tip, left, right]` for an arrow `a → b`; `None` when `a == b`.
/// Length `max(4 w, 12)` (at most the arrow length), half width = half the length.
pub fn arrow_head(a: (f32, f32), b: (f32, f32), width: f32) -> Option<[(f32, f32); 3]> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    if len == 0.0 {
        return None;
    }
    let (ux, uy) = (dx / len, dy / len);
    let l = (4.0 * width).max(12.0).min(len);
    let (bx, by) = (b.0 - ux * l, b.1 - uy * l);
    let h = l / 2.0;
    // Normal (-uy, ux) is "left" in y-down coordinates.
    Some([b, (bx - uy * h, by + ux * h), (bx + uy * h, by - ux * h)])
}

fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0)
    };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// Signed distance inside a triangle (> 0 inside), any winding.
fn tri_inside(p: (f32, f32), t: &[(f32, f32); 3]) -> f32 {
    let area = (t[1].0 - t[0].0) * (t[2].1 - t[0].1) - (t[1].1 - t[0].1) * (t[2].0 - t[0].0);
    let s = if area < 0.0 { -1.0 } else { 1.0 };
    (0..3)
        .map(|i| {
            let (a, b) = (t[i], t[(i + 1) % 3]);
            let (ex, ey) = (b.0 - a.0, b.1 - a.1);
            let l = ex.hypot(ey).max(1e-6);
            s * (ex * (p.1 - a.1) - ey * (p.0 - a.0)) / l
        })
        .fold(f32::MAX, f32::min)
}

/// Blend `s` onto `img`.
pub fn draw(img: &mut RgbaImage, s: &Shape) {
    let hw = (s.width / 2.0).max(0.5);
    let mut segs: Vec<((f32, f32), (f32, f32))> = Vec::new();
    let mut head = None;
    let pad = match s.tool {
        Tool::Rect => {
            let (x0, x1) = (s.a.0.min(s.b.0), s.a.0.max(s.b.0));
            let (y0, y1) = (s.a.1.min(s.b.1), s.a.1.max(s.b.1));
            segs.extend([
                ((x0, y0), (x1, y0)),
                ((x1, y0), (x1, y1)),
                ((x1, y1), (x0, y1)),
                ((x0, y1), (x0, y0)),
            ]);
            hw
        }
        Tool::Arrow => {
            let Some(h) = arrow_head(s.a, s.b, s.width) else {
                return;
            };
            // Shaft ends inside the head (its base midpoint pulled 1 px towards the tip).
            let base = ((h[1].0 + h[2].0) / 2.0, (h[1].1 + h[2].1) / 2.0);
            let (dx, dy) = (s.b.0 - base.0, s.b.1 - base.1);
            let l = dx.hypot(dy).max(1e-6);
            segs.push((s.a, (base.0 + dx / l, base.1 + dy / l)));
            head = Some(h);
            hw.max((h[1].0 - h[2].0).hypot(h[1].1 - h[2].1))
        }
    };
    let xs = [s.a.0, s.b.0];
    let ys = [s.a.1, s.b.1];
    let (w, h) = (img.width() as f32, img.height() as f32);
    let x0 = (xs[0].min(xs[1]) - pad - 1.0).floor().clamp(0.0, w) as u32;
    let x1 = (xs[0].max(xs[1]) + pad + 1.0).ceil().clamp(0.0, w) as u32;
    let y0 = (ys[0].min(ys[1]) - pad - 1.0).floor().clamp(0.0, h) as u32;
    let y1 = (ys[0].max(ys[1]) + pad + 1.0).ceil().clamp(0.0, h) as u32;
    let alpha = s.color[3] as f32 / 255.0;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let mut cov = segs
                .iter()
                .map(|&(a, b)| (hw + 0.5 - seg_dist(p, a, b)).clamp(0.0, 1.0))
                .fold(0.0, f32::max);
            if let Some(t) = &head {
                cov = cov.max((tri_inside(p, t) + 0.5).clamp(0.0, 1.0));
            }
            if cov > 0.0 {
                blend(img.get_pixel_mut(x, y), s.color, cov * alpha);
            }
        }
    }
}

fn blend(px: &mut image::Rgba<u8>, c: Rgba, a: f32) {
    let d = px.0;
    let da = d[3] as f32 / 255.0;
    let oa = a + da * (1.0 - a);
    if oa <= 0.0 {
        return;
    }
    let mix = |s: u8, d: u8| {
        ((s as f32 * a + d as f32 * da * (1.0 - a)) / oa)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    px.0 = [
        mix(c[0], d[0]),
        mix(c[1], d[1]),
        mix(c[2], d[2]),
        (oa * 255.0).round() as u8,
    ];
}

/// `base` with every shape drawn, in order.
pub fn render(base: &RgbaImage, shapes: &[Shape]) -> RgbaImage {
    let mut img = base.clone();
    for s in shapes {
        draw(&mut img, s);
    }
    img
}

/// Committed shapes plus the redo stack.
#[derive(Debug, Default)]
pub struct History {
    shapes: Vec<Shape>,
    redo: Vec<Shape>,
}

impl History {
    pub fn push(&mut self, s: Shape) {
        self.shapes.push(s);
        self.redo.clear();
    }
    /// `false` = nothing to undo.
    pub fn undo(&mut self) -> bool {
        self.shapes.pop().map(|s| self.redo.push(s)).is_some()
    }
    /// `false` = nothing to redo.
    pub fn redo(&mut self) -> bool {
        self.redo.pop().map(|s| self.shapes.push(s)).is_some()
    }
    pub fn shapes(&self) -> &[Shape] {
        &self.shapes
    }
}

/// Bar height, swatch size and gap in logical px (times the window scale).
pub const BAR_H: f32 = 44.0;
const SWATCH: f32 = 28.0;
const GAP: f32 = 6.0;

/// What a bar cell does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarHit {
    Color(usize),
    Tool(Tool),
}

/// Cells of the bar for a window `width` px wide at scale `k`: `n` swatches, then rect and
/// arrow, centred; rects `[x, y, w, h]` relative to the top of the bar.
pub fn bar_layout(width: f32, n: usize, k: f32) -> Vec<(BarHit, [f32; 4])> {
    let (s, g) = (SWATCH * k, GAP * k);
    let total = (n + 2) as f32 * s + (n + 1) as f32 * g + 2.0 * g;
    let mut x = ((width - total) / 2.0).max(0.0).floor();
    let y = ((BAR_H * k - s) / 2.0).floor();
    let mut out = Vec::with_capacity(n + 2);
    for i in 0..n {
        out.push((BarHit::Color(i), [x, y, s, s]));
        x += s + g;
    }
    x += 2.0 * g;
    for t in [Tool::Rect, Tool::Arrow] {
        out.push((BarHit::Tool(t), [x, y, s, s]));
        x += s + g;
    }
    out
}

/// The cell under `(x, y)` (bar-relative), if any.
pub fn bar_hit(width: f32, n: usize, k: f32, x: f32, y: f32) -> Option<BarHit> {
    bar_layout(width, n, k)
        .into_iter()
        .find(|(_, r)| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3])
        .map(|(h, _)| h)
}

/// Scale (≤ 1) that fits an image `img` into `area` (never 0).
pub fn fit(img: (u32, u32), area: (f32, f32)) -> f32 {
    let k = (area.0 / img.0.max(1) as f32)
        .min(area.1 / img.1.max(1) as f32)
        .min(1.0);
    k.max(0.01)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const RED: Rgba = [255, 0, 0, 255];

    fn white(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]))
    }

    #[test]
    fn colors_parse() {
        assert_eq!(parse_color("#f00"), Some(RED));
        assert_eq!(parse_color("#00ff0080"), Some([0, 255, 0, 128]));
        assert_eq!(parse_color("#123456"), Some([0x12, 0x34, 0x56, 255]));
        for bad in ["f00", "#ff", "#gggggg", "#12345", "", "#ffffffff0"] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
        let ten = ["#fff"; 10].join(",");
        assert_eq!(parse_colors(&ten).unwrap().len(), 10);
        assert_eq!(
            parse_colors(" #fff , #000,#fff,#fff,#fff,#fff,#fff,#fff,#fff,#fff").unwrap()[1],
            [0, 0, 0, 255]
        );
        assert!(parse_colors("#fff,#000").unwrap_err().contains("10"));
        assert!(parse_colors(&format!("{ten},#fff")).is_err());
        assert!(
            parse_colors(&ten.replacen("#fff", "red", 1))
                .unwrap_err()
                .contains("red")
        );
    }

    #[test]
    fn tool_names() {
        assert_eq!(Tool::parse("rect"), Some(Tool::Rect));
        assert_eq!(Tool::parse("arrow"), Some(Tool::Arrow));
        assert_eq!(Tool::parse("line"), None);
        assert_eq!(Tool::Arrow.name(), "arrow");
        assert_eq!(Tool::Rect.name(), "rect");
    }

    #[test]
    fn arrow_head_geometry() {
        let h = arrow_head((0.0, 0.0), (100.0, 0.0), 2.0).unwrap();
        assert_eq!(h, [(100.0, 0.0), (88.0, 6.0), (88.0, -6.0)]);
        // Wide stroke: length 4 w; pointing down.
        let h = arrow_head((0.0, 0.0), (0.0, 100.0), 5.0).unwrap();
        assert_eq!(h[0], (0.0, 100.0));
        assert!((h[1].1 - 80.0).abs() < 1e-4 && (h[1].0.abs() - 10.0).abs() < 1e-4);
        // Shorter than the head: capped at the arrow length.
        let h = arrow_head((0.0, 0.0), (6.0, 0.0), 2.0).unwrap();
        assert_eq!(h[1].0, 0.0);
        assert_eq!(arrow_head((3.0, 3.0), (3.0, 3.0), 2.0), None);
    }

    #[test]
    fn rect_outline_blends_inside_stays() {
        let mut img = white(40, 40);
        let s = Shape {
            tool: Tool::Rect,
            a: (10.0, 10.0),
            b: (30.0, 30.0),
            color: RED,
            width: 4.0,
        };
        draw(&mut img, &s);
        assert_eq!(img.get_pixel(10, 20).0, RED, "on the left edge");
        assert_eq!(img.get_pixel(20, 29).0, RED, "on the bottom edge");
        assert_eq!(
            img.get_pixel(20, 20).0,
            [255, 255, 255, 255],
            "inside untouched"
        );
        assert_eq!(
            img.get_pixel(2, 2).0,
            [255, 255, 255, 255],
            "outside untouched"
        );
        // Dragged the other way: same result.
        let mut img2 = white(40, 40);
        draw(
            &mut img2,
            &Shape {
                a: s.b,
                b: s.a,
                ..s
            },
        );
        assert_eq!(img, img2);
    }

    #[test]
    fn arrow_covers_shaft_and_head_translucent_blends() {
        let mut img = white(60, 20);
        let s = Shape {
            tool: Tool::Arrow,
            a: (5.0, 10.0),
            b: (55.0, 10.0),
            color: RED,
            width: 2.0,
        };
        draw(&mut img, &s);
        assert_eq!(img.get_pixel(20, 9).0, RED, "shaft");
        assert_eq!(img.get_pixel(46, 12).0, RED, "head wing");
        assert_eq!(img.get_pixel(20, 15).0, [255, 255, 255, 255]);
        let mut img = white(60, 20);
        draw(
            &mut img,
            &Shape {
                color: [255, 0, 0, 128],
                ..s
            },
        );
        let p = img.get_pixel(20, 9).0;
        assert!(p[0] == 255 && (126..=129).contains(&p[1]), "{p:?}");
    }

    #[test]
    fn mapped_and_trivial() {
        let s = Shape {
            tool: Tool::Rect,
            a: (10.0, 20.0),
            b: (30.0, 40.0),
            color: RED,
            width: 4.0,
        };
        let m = s.mapped(0.5, (100.0, 0.0));
        assert_eq!((m.a, m.b, m.width), ((105.0, 10.0), (115.0, 20.0), 2.0));
        assert!(!s.is_trivial());
        assert!(
            Shape {
                b: (11.0, 21.0),
                ..s
            }
            .is_trivial()
        );
    }

    #[test]
    fn history_undo_redo() {
        let s = |x: f32| Shape {
            tool: Tool::Rect,
            a: (0.0, 0.0),
            b: (x, x),
            color: RED,
            width: 1.0,
        };
        let mut h = History::default();
        assert!(!h.undo() && !h.redo());
        h.push(s(1.0));
        h.push(s(2.0));
        assert!(h.undo());
        assert_eq!(h.shapes(), &[s(1.0)]);
        assert!(h.redo());
        assert_eq!(h.shapes(), &[s(1.0), s(2.0)]);
        assert!(h.undo() && h.undo() && !h.undo());
        h.push(s(3.0));
        assert!(!h.redo(), "a new shape clears redo");
        assert_eq!(h.shapes(), &[s(3.0)]);
    }

    #[test]
    fn bar_layout_and_hit() {
        let cells = bar_layout(800.0, 10, 1.0);
        assert_eq!(cells.len(), 12);
        assert_eq!(cells[0].0, BarHit::Color(0));
        assert_eq!(cells[11].0, BarHit::Tool(Tool::Arrow));
        // Centred: equal margins.
        let l = cells[0].1[0];
        let r = 800.0 - (cells[11].1[0] + cells[11].1[2]);
        assert!((l - r).abs() < 1.0, "{l} {r}");
        let c3 = cells[3].1;
        assert_eq!(
            bar_hit(800.0, 10, 1.0, c3[0] + 2.0, c3[1] + 2.0),
            Some(BarHit::Color(3))
        );
        let t = cells[10].1;
        assert_eq!(
            bar_hit(800.0, 10, 1.0, t[0] + t[2] / 2.0, t[1] + t[3] / 2.0),
            Some(BarHit::Tool(Tool::Rect))
        );
        assert_eq!(bar_hit(800.0, 10, 1.0, 1.0, 1.0), None);
        assert_eq!(
            bar_hit(800.0, 10, 1.0, c3[0] + c3[2] + 1.0, c3[1] + 2.0),
            None,
            "gap"
        );
        // Scale 2 doubles everything.
        assert_eq!(bar_layout(1600.0, 10, 2.0)[3].1[2], c3[2] * 2.0);
    }

    #[test]
    fn fit_scales_down_only() {
        assert_eq!(fit((100, 50), (800.0, 600.0)), 1.0);
        assert_eq!(fit((1600, 900), (800.0, 900.0)), 0.5);
        assert_eq!(fit((1000, 2000), (1000.0, 500.0)), 0.25);
        assert!(fit((10, 10), (0.0, 0.0)) > 0.0);
    }

    /// `UPDATE=1` rewrites `fixtures/annotate/golden.png`.
    #[test]
    fn golden_png() {
        let mut base = RgbaImage::new(96, 64);
        for (x, y, p) in base.enumerate_pixels_mut() {
            *p = image::Rgba([(x * 2) as u8, (y * 3) as u8, 200, 255]);
        }
        let shapes = [
            Shape {
                tool: Tool::Rect,
                a: (8.0, 8.0),
                b: (50.0, 40.0),
                color: [255, 214, 0, 255],
                width: 3.0,
            },
            Shape {
                tool: Tool::Arrow,
                a: (90.0, 60.0),
                b: (40.0, 24.0),
                color: [230, 30, 60, 200],
                width: 2.5,
            },
        ];
        let out = render(&base, &shapes);
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/annotate/golden.png");
        if std::env::var_os("UPDATE").is_some() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            out.save(&path).unwrap();
        }
        let want = image::open(&path)
            .expect("golden missing: run with UPDATE=1")
            .to_rgba8();
        assert!(
            out == want,
            "golden differs: inspect with UPDATE=1 and git diff"
        );
        assert_eq!(render(&base, &[]), base);
    }
}
