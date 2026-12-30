//! Blitz document of the picker (plan D4): search line, chip row, a pooled 4-column tile grid
//! (scrolled by row so the selection stays visible), footer. Theme tokens from `ui::theme`
//! (kaihuman default); previews are `<img src=file://…>` served by `FileImages` rooted at the
//! capture temp dir. Every `NodeId` is cached at build: a key costs text/class writes + resolve.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use blitz_dom::NodeId;
use cascivo_blitz::{App, ColorScheme, InteractiveDocument, Options, Viewport};

use super::model::{COLS, Chip, Hit, Model, Tile, app_name};
use crate::ui::detail::escape;
use crate::ui::theme::{self, Theme};

/// Visible tile rows (the pool holds `ROWS * COLS` tiles).
pub const ROWS: usize = 3;
pub const POOL: usize = ROWS * COLS;

/// First visible row so that `sel` (tile index) is on screen, moving as little as possible.
pub fn top_for(top: usize, sel: Option<usize>, n: usize) -> usize {
    let rows = n.div_ceil(COLS);
    let max_top = rows.saturating_sub(ROWS);
    let top = top.min(max_top);
    match sel {
        Some(s) => {
            let r = s / COLS;
            if r < top {
                r
            } else if r >= top + ROWS {
                r + 1 - ROWS
            } else {
                top
            }
        }
        None => top,
    }
}

/// Two-letter-at-most monogram of an app name.
pub fn monogram(app: &str) -> String {
    app.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".into())
}

/// Title, sub line and monogram of a tile.
pub fn tile_text(m: &Model, t: &Tile) -> (String, String, String) {
    match t {
        Tile::Win(id) => match m.wins.iter().find(|w| w.id == *id) {
            Some(w) => {
                let app = app_name(&w.class);
                let title = if w.title.trim().is_empty() {
                    w.class.clone()
                } else {
                    w.title.clone()
                };
                let mono = monogram(&app);
                (title, app, mono)
            }
            None => (String::new(), String::new(), "?".into()),
        },
        Tile::Screen(n) => {
            let sub = m
                .outputs
                .iter()
                .find(|o| &o.name == n)
                .map(|o| format!("screen {}x{}", o.w, o.h))
                .unwrap_or_else(|| "screen".into());
            (n.clone(), sub, "\u{25a3}".into())
        }
    }
}

fn css(theme: &Theme) -> String {
    format!(
        ":root{{{}}}\n{}",
        theme.vars(),
        r#"
html,body{margin:0;padding:0;background:transparent;font-family:var(--font);font-size:var(--fs);color:var(--fg)}
.off{display:none !important}
#panel{box-sizing:border-box;width:720px;height:460px;background:var(--panel);border:1px solid var(--edge);border-radius:var(--radius);overflow:hidden;display:flex;flex-direction:column}
#bar{flex:none;box-sizing:border-box;display:flex;flex-direction:row;align-items:center;height:40px;padding:0 14px;border-bottom:1px solid var(--line);font-size:var(--t-in);white-space:nowrap;overflow:hidden}
#lead{flex:none;margin-right:10px;color:var(--accent-t);font-size:var(--t-sm);font-weight:600}
#pre{white-space:pre}
#caret{flex:none;width:2px;height:20px;background:var(--mark)}
#ph{color:var(--dim);margin-left:2px;overflow:hidden}
#cnt{flex:none;margin-left:auto;padding-left:12px;font-size:var(--t-sm);color:var(--dim)}
#chips{flex:none;box-sizing:border-box;display:flex;flex-direction:row;align-items:center;height:34px;padding:0 10px;border-bottom:1px solid var(--line);white-space:nowrap;overflow:hidden}
.chip{flex:none;display:flex;flex-direction:row;align-items:center;height:22px;line-height:22px;padding:0 8px;margin-right:4px;border-radius:var(--r-ctl);color:var(--dim);font-size:var(--t-sm)}
.chip .n{margin-left:5px;color:var(--dim-k)}
.chip.on{background:var(--bg2);color:var(--accent-t);font-weight:600}
.chip.hov{background:var(--hov)}
#grid{flex:1;position:relative;box-sizing:border-box;padding:8px 12px;display:flex;flex-direction:row;flex-wrap:wrap;align-content:flex-start;column-gap:10px;row-gap:8px;overflow:hidden}
.tile{flex:none;box-sizing:border-box;width:166px;height:108px;padding:4px;border:1px solid var(--line);border-radius:var(--r-row);overflow:hidden}
.tile.hov{background:var(--hov)}
.tile.sel,.tile.sel.hov{background:var(--sel);border-color:var(--mark)}
.th{box-sizing:border-box;width:156px;height:62px;border-radius:var(--r-key);background:var(--bg2);overflow:hidden;display:flex;align-items:center;justify-content:center}
.th img{display:block;max-width:156px;max-height:62px}
.mono{font-size:22px;font-weight:600;color:var(--dim-k)}
.tt{margin-top:4px;height:16px;line-height:16px;font-size:var(--t-md);white-space:nowrap;overflow:hidden}
.ta{height:14px;line-height:14px;font-size:var(--t-xs);color:var(--dim);white-space:nowrap;overflow:hidden}
#empty{box-sizing:border-box;width:100%;padding-top:110px;text-align:center;color:var(--dim);font-size:var(--t-lg)}
#foot{flex:none;box-sizing:border-box;display:flex;flex-direction:row;align-items:center;height:30px;padding:0 14px;border-top:1px solid var(--line);background:var(--foot-bg);font-size:var(--t-sm);color:var(--dim);white-space:nowrap;overflow:hidden}
#rt.on{color:var(--ok-t)}
#fh{margin-left:auto;display:flex;flex-direction:row;align-items:center}
.kc{flex:none;margin-left:5px;padding:0 4px;height:16px;line-height:16px;border:1px solid var(--edge);border-radius:var(--r-key);color:var(--dim-k)}
.fl{flex:none;margin-left:12px}
"#
    )
}

const TILE_HTML: &str = "<div class=\"tile off\"><div class=\"th\"><span class=\"mono\"></span></div>\
<div class=\"tt\"></div><div class=\"ta\"></div></div>";

fn skeleton(theme: &Theme) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>{css}</style></head><body>\
<div id=\"panel\">\
<div id=\"bar\"><span id=\"lead\">Share</span><span id=\"pre\"></span><span id=\"caret\"></span>\
<span id=\"ph\">Filter windows</span><span id=\"cnt\"></span></div>\
<div id=\"chips\"></div>\
<div id=\"grid\">{tiles}<div id=\"empty\" class=\"off\"></div></div>\
<div id=\"foot\"><span id=\"rt\"></span><span id=\"fh\">\
<span class=\"fl\">Pick</span><span class=\"kc\">\u{21b5}</span>\
<span class=\"fl\">Apps</span><span class=\"kc\">\u{21e5}</span>\
<span class=\"fl\">Token</span><span class=\"kc\">Alt R</span>\
<span class=\"fl\">Cancel</span><span class=\"kc\">Esc</span></span></div>\
</div></body></html>",
        css = css(theme),
        tiles = TILE_HTML.repeat(POOL),
    )
}

struct TileNodes {
    root: NodeId,
    th: NodeId,
    tt: NodeId,
    ta: NodeId,
}

/// What the DOM shows, read back (tests, trace).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snap {
    pub input: String,
    pub count: String,
    /// (label as drawn, active)
    pub chips: Vec<(String, bool)>,
    /// (title, sub, selected, has image)
    pub tiles: Vec<(String, String, bool, bool)>,
    pub empty: String,
    pub restore: String,
}

pub struct PickDoc {
    doc: InteractiveDocument,
    pre: NodeId,
    ph: NodeId,
    cnt: NodeId,
    chips_box: NodeId,
    chips: Vec<NodeId>,
    /// Chip labels last built (rebuilt only when they change).
    chip_keys: Vec<(String, usize)>,
    tiles: Vec<TileNodes>,
    /// Per pool slot: (tile, image) last drawn into the thumb.
    drawn: Vec<Option<(Tile, Option<PathBuf>)>>,
    empty: NodeId,
    rt: NodeId,
    top: usize,
    hovered: Option<NodeId>,
}

impl PickDoc {
    /// `images` = the capture temp dir (the only place `<img>` may load from).
    pub fn new(theme: &Theme, images: &Path) -> Result<Self> {
        let scheme = if theme.dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        };
        let opts = Options {
            color_scheme: scheme,
            viewport: Viewport::new(theme::PANEL_W, theme::PANEL_H, 1.0, scheme),
            lint: false,
            ..Options::default()
        };
        let mut doc = App::from_html(&skeleton(theme), opts)
            .build()
            .map_err(|e| anyhow!("share-pick document: {e}"))?;
        doc.dom().base().set_net_provider(std::sync::Arc::new(
            crate::ui::img_net::FileImages::new(images.to_path_buf()),
        ));
        let dom = doc.dom();
        let q = |s: &str| {
            dom.query(s)
                .ok_or_else(|| anyhow!("share-pick document: missing {s}"))
        };
        let (pre, ph, cnt, chips_box) = (q("#pre")?, q("#ph")?, q("#cnt")?, q("#chips")?);
        let (empty, rt) = (q("#empty")?, q("#rt")?);
        let mut tiles = Vec::new();
        for root in dom.query_all(".tile") {
            let (Some(th), Some(tt), Some(ta)) = (
                dom.query_in(root, ".th"),
                dom.query_in(root, ".tt"),
                dom.query_in(root, ".ta"),
            ) else {
                return Err(anyhow!("share-pick document: tile"));
            };
            tiles.push(TileNodes { root, th, tt, ta });
        }
        if tiles.len() != POOL {
            return Err(anyhow!("share-pick document: tile pool"));
        }
        Ok(PickDoc {
            doc,
            pre,
            ph,
            cnt,
            chips_box,
            chips: Vec::new(),
            chip_keys: Vec::new(),
            tiles,
            drawn: vec![None; POOL],
            empty,
            rt,
            top: 0,
            hovered: None,
        })
    }

    pub fn document(&mut self) -> &mut InteractiveDocument {
        &mut self.doc
    }

    /// Draw the model; `images` = finished previews.
    pub fn apply(&mut self, m: &Model, images: &HashMap<Tile, PathBuf>) {
        let vis = m.visible();
        let sel = m.sel.as_ref().and_then(|s| vis.iter().position(|t| t == s));
        self.top = top_for(self.top, sel, vis.len());
        let chips = m.chips();
        let keys: Vec<(String, usize)> = chips.iter().map(|c| (c.1.clone(), c.2)).collect();
        if keys != self.chip_keys {
            let html: String = chips
                .iter()
                .map(|(c, label, n)| {
                    let n = if matches!(c, Chip::Region) {
                        String::new()
                    } else {
                        format!("<span class=\"n\">{n}</span>")
                    };
                    format!("<span class=\"chip\">{}{n}</span>", escape(label))
                })
                .collect();
            let mut dom = self.doc.dom();
            dom.base().mutate().set_inner_html(self.chips_box, &html);
            self.chips = dom.query_all_in(self.chips_box, ".chip");
            self.chip_keys = keys;
            self.hovered = None;
        }
        let mut dom = self.doc.dom();
        for (n, (c, ..)) in self.chips.iter().zip(&chips) {
            dom.set_class(*n, "on", *c == m.chip);
        }
        dom.set_text(self.pre, &m.filter);
        dom.set_class(self.ph, "off", !m.filter.is_empty());
        let total = match m.chip {
            Chip::Screens => m.outputs.len(),
            _ => m.wins.len(),
        };
        let cnt = if m.chip == Chip::Region {
            String::new()
        } else {
            format!("{} of {}", vis.len(), total)
        };
        dom.set_text(self.cnt, &cnt);
        let empty = match (&m.chip, vis.is_empty()) {
            (Chip::Region, _) => Some("Press \u{21b5} to select a region"),
            (_, true) if m.wins.is_empty() && m.filter.is_empty() => Some("No windows to share"),
            (_, true) => Some("No matches"),
            _ => None,
        };
        dom.set_class(self.empty, "off", empty.is_none());
        dom.set_text(self.empty, empty.unwrap_or(""));
        dom.set_text(
            self.rt,
            if m.restore {
                "Restore token: on"
            } else {
                "Restore token: off"
            },
        );
        dom.set_class(self.rt, "on", m.restore);
        for (i, tn) in self.tiles.iter().enumerate() {
            let t = vis.get(self.top * COLS + i);
            dom.set_class(tn.root, "off", t.is_none());
            let Some(t) = t else {
                self.drawn[i] = None;
                continue;
            };
            dom.set_class(tn.root, "sel", m.sel.as_ref() == Some(t));
            let img = images.get(t).cloned();
            let want = Some((t.clone(), img.clone()));
            if self.drawn[i] != want {
                let (title, sub, mono) = tile_text(m, t);
                dom.set_text(tn.tt, &title);
                dom.set_text(tn.ta, &sub);
                let inner = match img.as_ref().and_then(|p| url::Url::from_file_path(p).ok()) {
                    Some(u) => format!("<img src=\"{}\">", escape(u.as_str())),
                    None => format!("<span class=\"mono\">{}</span>", escape(&mono)),
                };
                dom.base().mutate().set_inner_html(tn.th, &inner);
                self.drawn[i] = want;
            }
        }
        // Images the patch asked for (`FileImages` answers inside the mutation).
        dom.base().handle_messages();
        self.doc.resolve(0.0);
    }

    /// What is under panel point `(x, y)`: a chip, a tile (index into `visible()`), or nothing.
    pub fn hit(&mut self, x: f32, y: f32) -> Option<Hit> {
        let base: &blitz_dom::BaseDocument = &self.doc;
        let mut n = base.element_from_point(x, y);
        while let Some(id) = n {
            if let Some(i) = self.chips.iter().position(|c| *c == id) {
                return Some(Hit::Chip(i));
            }
            if let Some(i) = self.tiles.iter().position(|t| t.root == id) {
                return Some(Hit::Tile(self.top * COLS + i));
            }
            n = base.get_node(id)?.parent;
        }
        None
    }

    /// Hover fill on the chip/tile under `(x, y)`; `true` when it changed (repaint).
    pub fn hover(&mut self, x: f32, y: f32) -> bool {
        let want = match self.hit(x, y) {
            Some(Hit::Chip(i)) => self.chips.get(i).copied(),
            Some(Hit::Tile(i)) => self
                .tiles
                .get(i.saturating_sub(self.top * COLS))
                .map(|t| t.root),
            _ => None,
        };
        if want == self.hovered {
            return false;
        }
        let mut dom = self.doc.dom();
        if let Some(n) = self.hovered {
            dom.set_class(n, "hov", false);
        }
        if let Some(n) = want {
            dom.set_class(n, "hov", true);
        }
        self.hovered = want;
        self.doc.resolve(0.0);
        true
    }

    /// Centre of pool tile `i` / chip `i` in panel px (tests drive clicks with it).
    pub fn centre_of(&self, hit: &Hit) -> Option<(f32, f32)> {
        let id = match hit {
            Hit::Chip(i) => *self.chips.get(*i)?,
            Hit::Tile(i) => self.tiles.get(i.checked_sub(self.top * COLS)?)?.root,
            Hit::Outside => return None,
        };
        let base: &blitz_dom::BaseDocument = &self.doc;
        let node = base.get_node(id)?;
        let p = node.absolute_position(0.0, 0.0);
        let s = node.final_layout().size;
        Some((p.x + s.width / 2.0, p.y + s.height / 2.0))
    }

    pub fn snapshot(&mut self) -> Snap {
        let dom = self.doc.dom();
        let off = |n: NodeId| dom.has_class(n, "off");
        let mut s = Snap {
            input: dom.text(self.pre),
            count: dom.text(self.cnt),
            empty: if off(self.empty) {
                String::new()
            } else {
                dom.text(self.empty)
            },
            restore: dom.text(self.rt),
            ..Snap::default()
        };
        for c in &self.chips {
            s.chips.push((dom.text(*c), dom.has_class(*c, "on")));
        }
        for t in &self.tiles {
            if off(t.root) {
                continue;
            }
            let img = dom.query_in(t.th, "img").is_some();
            s.tiles.push((
                dom.text(t.tt),
                dom.text(t.ta),
                dom.has_class(t.root, "sel"),
                img,
            ));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use magic_sys::xdph::{Out, Win};
    use palette_core::model::{Key, PaletteKey};

    fn win(id: u32, class: &str, title: &str) -> Win {
        Win {
            id,
            class: class.into(),
            title: title.into(),
            addr: None,
        }
    }

    fn model(n: u32) -> Model {
        let wins = (1..=n)
            .map(|i| {
                win(
                    i,
                    if i % 2 == 0 { "kitty" } else { "firefox" },
                    &format!("w{i:02}"),
                )
            })
            .collect();
        let mut m = Model::new(wins, None, true, true);
        m.set_outputs(vec![Out {
            name: "DP-1".into(),
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        }]);
        m
    }

    #[test]
    fn scroll_keeps_selection_visible() {
        assert_eq!(top_for(0, Some(0), 20), 0);
        assert_eq!(top_for(0, Some(11), 20), 0);
        assert_eq!(top_for(0, Some(12), 20), 1); // row 3 -> top 1
        assert_eq!(top_for(1, Some(19), 20), 2); // row 4 -> top 2
        assert_eq!(top_for(2, Some(0), 20), 0);
        assert_eq!(top_for(2, Some(9), 20), 2); // row 2 still visible
        assert_eq!(top_for(5, None, 8), 0); // clamp: 2 rows fit
        assert_eq!(top_for(3, None, 0), 0);
    }

    #[test]
    fn monograms_and_tile_text() {
        assert_eq!(monogram("kitty"), "K");
        assert_eq!(monogram("--"), "?");
        let m = model(2);
        assert_eq!(
            tile_text(&m, &Tile::Win(2)),
            ("w02".into(), "kitty".into(), "K".into())
        );
        assert_eq!(
            tile_text(&m, &Tile::Screen("DP-1".into())).1,
            "screen 1920x1080"
        );
    }

    #[test]
    fn doc_draws_chips_tiles_and_scrolls() {
        let d = tempfile::tempdir().unwrap();
        let mut doc = PickDoc::new(&Theme::dark(), d.path()).unwrap();
        let mut m = model(20);
        doc.apply(&m, &HashMap::new());
        let s = doc.snapshot();
        assert_eq!(
            s.chips,
            [
                ("All20".to_string(), true),
                ("firefox10".into(), false),
                ("kitty10".into(), false),
                ("Screens1".into(), false),
                ("Region".into(), false)
            ]
        );
        assert_eq!(s.tiles.len(), POOL);
        assert!(s.tiles[0].2, "first tile selected");
        assert_eq!(s.count, "20 of 20");
        assert_eq!(s.restore, "Restore token: on");
        // move down 3 rows: the grid scrolls one row
        for _ in 0..3 {
            m.key(PaletteKey::plain(Key::Down));
        }
        doc.apply(&m, &HashMap::new());
        let s = doc.snapshot();
        let sel: Vec<_> = s.tiles.iter().filter(|t| t.2).collect();
        assert_eq!(sel.len(), 1);
        assert_eq!(doc.top, 1);
        // filter: no matches
        m.text("zzz");
        doc.apply(&m, &HashMap::new());
        let s = doc.snapshot();
        assert!(s.tiles.is_empty());
        assert_eq!(s.empty, "No matches");
        assert_eq!(s.input, "zzz");
    }

    #[test]
    fn hit_test_and_image_swap() {
        let d = tempfile::tempdir().unwrap();
        let png = d.path().join("1.png");
        image::RgbaImage::from_pixel(160, 90, image::Rgba([0, 200, 0, 255]))
            .save(&png)
            .unwrap();
        let mut doc = PickDoc::new(&Theme::dark(), d.path()).unwrap();
        let m = model(5);
        let mut imgs = HashMap::new();
        doc.apply(&m, &imgs);
        let (x, y) = doc.centre_of(&Hit::Tile(2)).unwrap();
        assert_eq!(doc.hit(x, y), Some(Hit::Tile(2)));
        let (x, y) = doc.centre_of(&Hit::Chip(1)).unwrap();
        assert_eq!(doc.hit(x, y), Some(Hit::Chip(1)));
        assert_eq!(doc.hit(700.0, 450.0), None);
        assert!(doc.hover(x, y));
        assert!(!doc.hover(x, y));
        let first = m.visible()[0].clone();
        imgs.insert(first, png);
        doc.apply(&m, &imgs);
        let s = doc.snapshot();
        assert!(s.tiles[0].3, "image drawn");
        assert!(!s.tiles[1].3);
        // painted pixels: the green preview shows up inside the first tile's thumb
        let mut p = crate::shell::buffers::Painter::default();
        let (tx, ty) = doc.centre_of(&Hit::Tile(0)).unwrap();
        let rgba = p
            .paint(doc.document(), theme::PANEL_W, theme::PANEL_H, 1.0)
            .to_vec();
        let at = |x: f32, y: f32| {
            let i = (y as usize * theme::PANEL_W as usize + x as usize) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2]]
        };
        let px = at(tx, ty - 20.0);
        assert!(px[1] > 150 && px[0] < 60, "thumb pixel {px:?}");
    }

    #[test]
    fn region_chip_shows_hint() {
        let d = tempfile::tempdir().unwrap();
        let mut doc = PickDoc::new(&Theme::dark(), d.path()).unwrap();
        let mut m = model(2);
        let last = m.chips().len() - 1;
        m.click(Hit::Chip(last));
        doc.apply(&m, &HashMap::new());
        let s = doc.snapshot();
        assert!(s.empty.contains("region"));
        assert!(s.tiles.is_empty());
        assert_eq!(s.chips.last(), Some(&("Region".to_string(), true)));
    }
}
