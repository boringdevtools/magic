//! Layer shell: panel geometry, wl_shm pixel work and the CPU painter.
//!
//! The layer surface covers the whole output; the palette is its own Blitz document the size of
//! the panel (blitz-paint cannot paint a sub-rectangle of a larger document, spike T0.4). The
//! shell fills the backdrop with a constant dim colour itself and composites the panel at its
//! place: never a full-output vello paint. Geometry follows kaihuman's desktop palette
//! (`placement: 'center'`: panel centred, `min(W, 92vw)` x `min(H, 70vh)`, backdrop
//! `rgba(0, 0, 0, 0.55)`); W x H = the UI document size (720 x 460, `ui::theme`).
//! Owner: T1.5 (docs/plans/palette-3-plan.md).

use anyrender::ImageRenderer;
use anyrender_vello_cpu::VelloCpuImageRenderer;

/// Panel size in logical px: the UI document's fixed size (`ui::theme`, T1.4), clamped like
/// kaihuman's `min(620px, 92vw)` x `min(420px, 70vh)` on small outputs.
pub use crate::ui::theme::{PANEL_H, PANEL_W};
/// Backdrop, premultiplied ARGB8888: black at alpha 0.55 (0x8c).
pub const DIM: u32 = 0x8c00_0000;

/// A rectangle (logical or buffer px, as the caller says).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x as f64
            && y >= self.y as f64
            && x < (self.x + self.w) as f64
            && y < (self.y + self.h) as f64
    }

    /// Scale logical → buffer px. Edges are rounded so adjacent rects stay adjacent.
    pub fn scaled(&self, scale: f64) -> Rect {
        let x0 = (self.x as f64 * scale).round() as u32;
        let y0 = (self.y as f64 * scale).round() as u32;
        let x1 = ((self.x + self.w) as f64 * scale).round() as u32;
        let y1 = ((self.y + self.h) as f64 * scale).round() as u32;
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }

    /// Smallest rect holding both (an empty rect is ignored).
    pub fn union(&self, o: &Rect) -> Rect {
        if self.w == 0 || self.h == 0 {
            return *o;
        }
        if o.w == 0 || o.h == 0 {
            return *self;
        }
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect {
            x,
            y,
            w: (self.x + self.w).max(o.x + o.w) - x,
            h: (self.y + self.h).max(o.y + o.h) - y,
        }
    }
}

/// Smallest gap between the panel and the surface edge, logical px.
const PANEL_MARGIN: u32 = 8;

/// Panel rect in logical px inside a `w` x `h` logical surface.
pub fn panel_rect(w: u32, h: u32) -> Rect {
    // The document is laid out at PANEL_W x PANEL_H: shrink only when it does not fit (a
    // percentage cap clipped the footer on short outputs, e.g. 800x520).
    let pw = PANEL_W.min(w.saturating_sub(2 * PANEL_MARGIN)).max(1);
    let ph = PANEL_H.min(h.saturating_sub(2 * PANEL_MARGIN)).max(1);
    Rect {
        x: (w.saturating_sub(pw)) / 2,
        y: (h.saturating_sub(ph)) / 2,
        w: pw,
        h: ph,
    }
}

/// Buffer size in px for a logical size at `scale` (integer or fractional).
pub fn buffer_size(w: u32, h: u32, scale: f64) -> (u32, u32) {
    (
        (w as f64 * scale).round() as u32,
        (h as f64 * scale).round() as u32,
    )
}

/// Fill `r` (buffer px, clipped) of an ARGB8888 little-endian canvas with `argb`.
pub fn fill(canvas: &mut [u8], stride: usize, r: Rect, argb: u32) {
    let px = argb.to_le_bytes();
    let width = stride / 4;
    let rows = canvas.len() / stride;
    let x1 = ((r.x + r.w) as usize).min(width);
    let y1 = ((r.y + r.h) as usize).min(rows);
    for y in (r.y as usize)..y1 {
        let row = &mut canvas[y * stride..y * stride + stride];
        for x in (r.x as usize)..x1 {
            row[x * 4..x * 4 + 4].copy_from_slice(&px);
        }
    }
}

/// Composite premultiplied RGBA (`at.w` x `at.h`, vello_cpu order) at `(at.x, at.y)` over the
/// constant `under` colour into an ARGB8888 LE canvas (B, G, R, A bytes). Reading the
/// destination is not needed: under the panel there is always the backdrop.
pub fn composite(canvas: &mut [u8], stride: usize, at: Rect, rgba: &[u8], under: u32) {
    let (at_x, at_y, w, h) = (at.x, at.y, at.w, at.h);
    let [ub, ug, ur, ua] = under.to_le_bytes();
    let width = stride / 4;
    let rows = canvas.len() / stride;
    let cols = (w as usize).min(width.saturating_sub(at_x as usize));
    let lines = (h as usize).min(rows.saturating_sub(at_y as usize));
    for y in 0..lines {
        let src = &rgba[y * w as usize * 4..][..cols * 4];
        let off = (at_y as usize + y) * stride + at_x as usize * 4;
        let dst = &mut canvas[off..off + cols * 4];
        for (d, s) in dst
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src.as_chunks::<4>().0)
        {
            let a = s[3];
            if a == 255 {
                d.copy_from_slice(&[s[2], s[1], s[0], 255]);
            } else if a == 0 {
                d.copy_from_slice(&[ub, ug, ur, ua]);
            } else {
                let k = 255 - a as u16;
                let mix = |src: u8, und: u8| (src as u16 + (und as u16 * k + 127) / 255) as u8;
                d.copy_from_slice(&[mix(s[2], ub), mix(s[1], ug), mix(s[0], ur), mix(a, ua)]);
            }
        }
    }
}

/// CPU painter for the panel document: Blitz → vello_cpu → premultiplied RGBA.
#[derive(Default)]
pub struct Painter {
    renderer: Option<(VelloCpuImageRenderer, u32, u32)>,
    rgba: Vec<u8>,
    /// `(w, h, scale bits)` the pixels in `rgba` show, while the document is unchanged.
    kept: Option<(u32, u32, u64)>,
}

impl Painter {
    /// [`paint`](Self::paint), unless `doc` has no DOM change (Blitz `has_changes`, which every
    /// mutation sets; the palette has no transitions, hover or scroll state) since the last call
    /// at the same size and scale: then the kept pixels. A warm show of an unchanged palette
    /// skips its ~2-3 ms paint. `true` = painted.
    pub fn paint_kept(
        &mut self,
        doc: &mut blitz_dom::BaseDocument,
        w: u32,
        h: u32,
        scale: f64,
    ) -> (&[u8], bool) {
        let key = (w, h, scale.to_bits());
        if self.kept == Some(key) && !doc.has_changes() {
            return (&self.rgba, false);
        }
        doc.clear_changes();
        self.paint(doc, w, h, scale);
        self.kept = Some(key);
        (&self.rgba, true)
    }

    /// Paint `doc` (already resolved for a `w` x `h` px viewport at `scale`). Returns RGBA.
    pub fn paint(
        &mut self,
        doc: &mut blitz_dom::BaseDocument,
        w: u32,
        h: u32,
        scale: f64,
    ) -> &[u8] {
        let r = match &mut self.renderer {
            Some((r, rw, rh)) if *rw == w && *rh == h => r,
            slot => {
                *slot = Some((VelloCpuImageRenderer::new(w, h), w, h));
                &mut slot.as_mut().expect("just set").0
            }
        };
        r.reset();
        self.kept = None;
        self.rgba.clear();
        self.rgba.resize(w as usize * h as usize * 4, 0);
        r.render(
            |scene| blitz_paint::paint_scene(scene, doc, scale, w, h, 0, 0),
            &mut self.rgba,
        );
        &self.rgba
    }
}

/// Make the document's viewport match the panel (px size, scale); `true` if it changed.
pub fn set_viewport(doc: &mut blitz_dom::BaseDocument, w: u32, h: u32, scale: f64) -> bool {
    let vp = doc.viewport();
    if vp.window_size == (w, h) && (vp.hidpi_scale as f64 - scale).abs() < 1e-6 {
        return false;
    }
    let mut next = vp.clone();
    next.window_size = (w, h);
    next.hidpi_scale = scale as f32;
    doc.set_viewport(next);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_geometry() {
        let cases = [
            (
                (1920, 1080),
                Rect {
                    x: 600,
                    y: 310,
                    w: 720,
                    h: 460,
                },
            ),
            (
                (3840, 2160),
                Rect {
                    x: 1560,
                    y: 850,
                    w: 720,
                    h: 460,
                },
            ),
            (
                (800, 520),
                Rect {
                    x: 40,
                    y: 30,
                    w: 720,
                    h: 460,
                },
            ),
            (
                (600, 400),
                Rect {
                    x: 8,
                    y: 8,
                    w: 584,
                    h: 384,
                },
            ),
            (
                (0, 0),
                Rect {
                    x: 0,
                    y: 0,
                    w: 1,
                    h: 1,
                },
            ),
        ];
        for ((w, h), want) in cases {
            assert_eq!(panel_rect(w, h), want, "{w}x{h}");
        }
    }

    #[test]
    fn scale_and_union() {
        let r = Rect {
            x: 650,
            y: 330,
            w: 620,
            h: 420,
        };
        assert_eq!(
            r.scaled(2.0),
            Rect {
                x: 1300,
                y: 660,
                w: 1240,
                h: 840
            }
        );
        assert_eq!(
            r.scaled(1.25),
            Rect {
                x: 813,
                y: 413,
                w: 775,
                h: 525
            }
        );
        assert_eq!(buffer_size(1536, 864, 1.25), (1920, 1080));
        let a = Rect {
            x: 0,
            y: 0,
            w: 2,
            h: 2,
        };
        let b = Rect {
            x: 3,
            y: 1,
            w: 1,
            h: 4,
        };
        assert_eq!(
            a.union(&b),
            Rect {
                x: 0,
                y: 0,
                w: 4,
                h: 5
            }
        );
        assert_eq!(Rect::default().union(&b), b);
        assert!(r.contains(650.0, 330.0) && !r.contains(1270.0, 330.0) && !r.contains(10.0, 10.0));
    }

    #[test]
    fn fill_and_composite() {
        // 4x3 canvas, stride 16.
        let mut c = vec![0u8; 4 * 4 * 3];
        fill(
            &mut c,
            16,
            Rect {
                x: 0,
                y: 0,
                w: 99,
                h: 99,
            },
            DIM,
        );
        assert!(c.chunks(4).all(|p| p == [0, 0, 0, 0x8c]));
        // 2x1 source: opaque red, half-transparent premultiplied green, at (1, 2).
        let src = [255, 0, 0, 255, 0, 128, 0, 128];
        composite(
            &mut c,
            16,
            Rect {
                x: 1,
                y: 2,
                w: 2,
                h: 1,
            },
            &src,
            DIM,
        );
        fn px(c: &[u8], x: usize, y: usize) -> [u8; 4] {
            c[y * 16 + x * 4..y * 16 + x * 4 + 4].try_into().unwrap()
        }
        assert_eq!(px(&c, 1, 2), [0, 0, 255, 255]); // B G R A
        // a = 128 + 0x8c * 127 / 255 = 128 + 70 = 198
        assert_eq!(px(&c, 2, 2), [0, 128, 0, 198]);
        assert_eq!(px(&c, 0, 2), [0, 0, 0, 0x8c]);
        // Clipped at the right edge, no panic.
        composite(
            &mut c,
            16,
            Rect {
                x: 3,
                y: 0,
                w: 2,
                h: 1,
            },
            &src,
            DIM,
        );
        assert_eq!(px(&c, 3, 0), [0, 0, 255, 255]);
        // Transparent source pixel = backdrop.
        composite(
            &mut c,
            16,
            Rect {
                x: 0,
                y: 0,
                w: 1,
                h: 1,
            },
            &[9, 9, 9, 0],
            DIM,
        );
        assert_eq!(px(&c, 0, 0), [0, 0, 0, 0x8c]);
    }
}
