//! The window frame (pure): background, the annotated image fitted at `Layout::k` (scaled copy
//! cached per history generation and size), the shape being dragged, and the color bar
//! (swatches, a ring on the chosen one, rect/arrow tool icons, the chosen tool highlighted).

use image::RgbaImage;
use image::imageops::{self, FilterType};

use super::Editor;
use super::draw::{self, BarHit, Shape, Tool};

const BG: [u8; 4] = [0x20, 0x20, 0x20, 0xff];
const BAR_BG: [u8; 4] = [0x16, 0x16, 0x16, 0xff];
const SEL_BG: [u8; 4] = [0x44, 0x44, 0x44, 0xff];
const ICON: [u8; 4] = [0xdd, 0xdd, 0xdd, 0xff];
const RING: [u8; 4] = [0xff, 0xff, 0xff, 0xff];

/// Cache of the scaled annotated image.
#[derive(Default)]
pub struct View {
    key: Option<(u64, u32, u32)>,
    scaled: RgbaImage,
}

fn fill(img: &mut RgbaImage, r: [f32; 4], c: [u8; 4]) {
    let (w, h) = img.dimensions();
    let x0 = (r[0].max(0.0) as u32).min(w);
    let y0 = (r[1].max(0.0) as u32).min(h);
    let x1 = ((r[0] + r[2]).max(0.0) as u32).min(w);
    let y1 = ((r[1] + r[3]).max(0.0) as u32).min(h);
    for y in y0..y1 {
        for x in x0..x1 {
            img.put_pixel(x, y, image::Rgba(c));
        }
    }
}

impl View {
    /// The frame for `ed`'s window size.
    pub fn frame(&mut self, ed: &Editor) -> RgbaImage {
        let (w, h) = (ed.win.0.max(1.0) as u32, ed.win.1.max(1.0) as u32);
        let l = ed.layout();
        let mut f = RgbaImage::from_pixel(w, h, image::Rgba(BG));
        let sw = ((ed.base.width() as f32 * l.k).round() as u32).max(1);
        let sh = ((ed.base.height() as f32 * l.k).round() as u32).max(1);
        if self.key != Some((ed.generation, sw, sh)) {
            let full = ed.output();
            self.scaled = if (sw, sh) == full.dimensions() {
                full
            } else {
                imageops::resize(&full, sw, sh, FilterType::Triangle)
            };
            self.key = Some((ed.generation, sw, sh));
        }
        imageops::overlay(&mut f, &self.scaled, l.off.0 as i64, l.off.1 as i64);
        if let Some(s) = ed.preview() {
            draw::draw(&mut f, &s.mapped(l.k, l.off));
        }
        self.bar(&mut f, ed, l.bar_y);
        f
    }

    fn bar(&self, f: &mut RgbaImage, ed: &Editor, y: f32) {
        fill(f, [0.0, y, ed.win.0, ed.win.1 - y], BAR_BG);
        let k = ed.ui;
        for (hit, r) in draw::bar_layout(ed.win.0, ed.colors.len(), k) {
            let r = [r[0], r[1] + y, r[2], r[3]];
            match hit {
                BarHit::Color(i) => {
                    if i == ed.color {
                        let p = 3.0 * k;
                        fill(
                            f,
                            [r[0] - p, r[1] - p, r[2] + 2.0 * p, r[3] + 2.0 * p],
                            RING,
                        );
                        fill(
                            f,
                            [r[0] - p / 2.0, r[1] - p / 2.0, r[2] + p, r[3] + p],
                            BAR_BG,
                        );
                    }
                    let mut c = ed.colors[i];
                    c[3] = 255;
                    fill(f, r, c);
                }
                BarHit::Copy | BarHit::Save => {
                    fill(f, r, SEL_BG);
                    draw::draw_button_text(f, hit, r, k, ICON);
                }
                BarHit::Tool(t) => {
                    if t == ed.tool {
                        fill(f, r, SEL_BG);
                    }
                    let m = 7.0 * k;
                    let (a, b) = match t {
                        Tool::Rect => ((r[0] + m, r[1] + m), (r[0] + r[2] - m, r[1] + r[3] - m)),
                        Tool::Arrow => ((r[0] + m, r[1] + r[3] - m), (r[0] + r[2] - m, r[1] + m)),
                    };
                    let s = Shape {
                        tool: t,
                        a,
                        b,
                        color: ICON,
                        width: 2.0 * k,
                    };
                    draw::draw(f, &s);
                }
            }
        }
    }
}

/// RGBA → softbuffer's `0RGB` words.
pub fn to_xrgb(img: &RgbaImage, out: &mut [u32]) {
    for (p, o) in img.pixels().zip(out.iter_mut()) {
        let [r, g, b, _] = p.0;
        *o = (r as u32) << 16 | (g as u32) << 8 | b as u32;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{BAR_H, parse_args};
    use super::*;

    fn editor() -> Editor {
        let args: Vec<String> = ["--in", "a", "--out", "b"].map(String::from).to_vec();
        let mut base = RgbaImage::from_pixel(800, 200, image::Rgba([0, 0, 255, 255]));
        base.put_pixel(0, 0, image::Rgba([0, 255, 0, 255]));
        let mut e = Editor::new(base, &parse_args(&args).unwrap());
        e.resize(800.0, 200.0 + BAR_H, 1.0);
        e
    }

    #[test]
    fn frame_has_image_bar_and_preview() {
        let mut e = editor();
        let mut v = View::default();
        let f = v.frame(&e);
        assert_eq!(f.dimensions(), (800, 244));
        assert_eq!(f.get_pixel(0, 0).0, [0, 255, 0, 255], "image at 1:1");
        let cells = draw::bar_layout(800.0, 10, 1.0);
        let c = |i: usize| (cells[i].1[0] as u32 + 14, 200 + cells[i].1[1] as u32 + 14);
        let (x, y) = c(2);
        assert_eq!(f.get_pixel(x, y).0, e.colors[2]);
        // Ring around the chosen swatch (0), none around 1.
        let r0 = cells[0].1;
        assert_eq!(f.get_pixel(r0[0] as u32 - 3, 210).0, RING);
        assert_eq!(f.get_pixel(cells[1].1[0] as u32 - 3, 210).0, BAR_BG);
        // Arrow (default tool) highlighted, rect not.
        let t = cells[11].1;
        assert_eq!(
            f.get_pixel(t[0] as u32 + 1, 200 + t[1] as u32 + 1).0,
            SEL_BG
        );
        let t = cells[10].1;
        assert_eq!(
            f.get_pixel(t[0] as u32 + 1, 200 + t[1] as u32 + 1).0,
            BAR_BG
        );
        // Dragging shows a preview; the cache follows the history.
        e.press(100.0, 100.0);
        e.motion(300.0, 100.0);
        let f = v.frame(&e);
        assert_eq!(f.get_pixel(150, 100).0, e.colors[0]);
        e.release(300.0, 100.0);
        assert_eq!(v.frame(&e).get_pixel(150, 100).0, e.colors[0]);
    }

    #[test]
    fn frame_scales_large_images() {
        let mut e = editor();
        e.resize(400.0, 100.0 + BAR_H, 1.0);
        let f = View::default().frame(&e);
        assert_eq!(f.dimensions(), (400, 144));
        assert_eq!(f.get_pixel(200, 50).0, [0, 0, 255, 255]);
        assert_eq!(f.get_pixel(200, 120).0, BAR_BG);
        let mut out = vec![0u32; 400 * 144];
        to_xrgb(&f, &mut out);
        assert_eq!(out[50 * 400 + 200], 0x0000ff);
    }
}
