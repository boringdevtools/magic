//! CSS of the built-in editor (theme variables). Owner: E2.1 (S2).
//!
//! Monospace grid: rows are fixed height and `white-space: pre`, so the caret and the selection
//! are inline spans and no font metric is needed to place them. The row rules of the switcher
//! overlay repeat the palette list's (`theme::css`) so `ui/rows.rs` markup looks the same.

use super::theme::Theme;

/// Row height in CSS px (the grid's line height).
pub const ROW_H: f32 = 22.0;
/// Text area padding in CSS px.
pub const PAD_X: f32 = 20.0;
pub const PAD_Y: f32 = 16.0;
/// Monospace font size in CSS px.
pub const FONT_PX: f32 = 14.0;
/// Height of the status line in CSS px.
pub const FOOT_H: f32 = 28.0;
/// Width reserved at the right for the scroll thumb in CSS px.
pub const THUMB_W: f32 = 6.0;
/// Widest text column in display cells; a wider window centres it.
pub const MAX_COLS: usize = 84;
/// Rows carry this much left padding (room for the quote bar); `#rows` starts that far left of
/// the text column so text still starts at the column's x.
pub const ROW_LEAD: f32 = 4.0;

fn hex(c: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// The fill behind the current find match as an opaque colour, and the text colour on it is
/// `--fg`. `--hitc` (warning at 60 % over `bg`) when `fg` reads on it at 4.5:1, else a lighter
/// 35 % warning mix.
pub fn match_current_bg(theme: &Theme) -> [u8; 4] {
    let c = |t: &str| theme.color(t).unwrap_or([0, 0, 0, 255]);
    let (bg, fg, warn) = (c("bg"), c("fg"), c("warning"));
    let hitc = super::theme::mix(bg, warn, 0.6);
    if super::theme::ratio(fg, hitc) >= super::theme::AA_TEXT {
        hitc
    } else {
        super::theme::mix(bg, warn, 0.35)
    }
}

pub fn css(theme: &Theme) -> String {
    let vars = theme.vars();
    format!(
        ":root{{{vars}}}\n:root{{--mcbg:{}}}\n{}{}{}",
        hex(match_current_bg(theme)),
        r#"
html,body{margin:0;padding:0;background:var(--bg);color:var(--fg);font-family:var(--font);font-size:14px}
.off{display:none !important}
#ed{position:relative;display:flex;flex-direction:column;overflow:hidden;background:var(--bg)}
#main{position:relative;flex:1;overflow:hidden}
#rows{position:absolute;left:16px;top:16px;right:26px;bottom:0;overflow:hidden;font-family:monospace;font-size:14px}
.r{box-sizing:border-box;height:22px;line-height:22px;padding-left:4px;white-space:pre;overflow:hidden}
.r span{white-space:pre}
.r.cur{background:var(--hov)}
.r .s{background:var(--sel)}
.r .m{background:var(--hit)}
.r .mc{background:var(--mcbg);color:var(--fg)}
.r .p{text-decoration:underline}
.r .c{display:inline-block;width:0;height:20px;border-left:2px solid var(--accent);margin-right:-2px;vertical-align:top}
.r .k{color:var(--dim)}
.r.h1{color:var(--accent-t);font-weight:600}
.r.h2{color:var(--fg);font-weight:600}
.r.h3{color:var(--fg);font-weight:600}
.r.li{color:var(--fg)}
.r.q{color:var(--dim);border-left:2px solid var(--edge);padding-left:2px}
.r.f{color:var(--dim)}
.r.cd{color:var(--ok-t);background:var(--bg2)}
#probe{position:absolute;left:0;top:0;visibility:hidden;white-space:pre;font-family:monospace;font-size:14px}
#ph{position:absolute;left:20px;top:16px;height:22px;line-height:22px;color:var(--dim);font-family:monospace;font-size:14px}
#thumb{position:absolute;right:2px;width:6px;border-radius:3px;background:var(--edge)}
.r .tk{color:var(--info-t)}
.r .ty{color:var(--accent-t)}
.r .ts{color:var(--ok-t)}
.r .tn{color:var(--warn-t)}
.r .tc,.r .tp{color:var(--dim)}
#nums{position:absolute;top:16px;text-align:right;font-family:monospace;font-size:14px;color:var(--dim)}
.g{height:22px;line-height:22px;white-space:pre}
#fb,#pb{position:absolute;right:16px;top:8px;box-sizing:border-box;display:flex;padding:0 10px;background:var(--foot-bg);border:1px solid var(--edge);border-radius:var(--r-ctl);font-size:var(--t-md)}
#fb{flex-direction:column}
.fl{display:flex;flex-direction:row;align-items:center;height:30px}
#rb{border-top:1px solid var(--edge)}
#fb{min-width:200px}
#fq,#rq{height:18px;line-height:18px;color:var(--fg);white-space:pre}
.on,#pq{border-right:2px solid var(--accent);padding-right:1px}
#pb{left:10%;right:10%;height:36px;flex-direction:row;align-items:center}
#pl{color:var(--accent-t);margin-right:12px;white-space:pre}
#pq{height:18px;line-height:18px;color:var(--fg);white-space:pre;overflow:hidden}
#pn{margin-left:12px;color:var(--dim);white-space:pre}
#fn{margin-left:auto;padding-left:10px;color:var(--dim)}
#sw.low{top:52px}
#sw{position:absolute;left:10%;right:10%;top:24px;box-sizing:border-box;max-height:calc(var(--list-h) + 14px);overflow:hidden;background:var(--foot-bg);border:1px solid var(--edge);border-radius:min(var(--radius),10px);padding:6px}
#foot{box-sizing:border-box;display:flex;flex-direction:row;align-items:center;justify-content:space-between;height:28px;padding:0 16px;background:var(--foot-bg);border-top:1px solid var(--line);font-size:var(--t-sm);color:var(--dim)}
#fl,#fr{display:flex;flex-direction:row;align-items:center;white-space:pre}
#fl{overflow:hidden}
#fr{flex-shrink:0}
#title{color:var(--accent-t);margin-right:10px}
#sv{margin-right:10px;color:var(--dim)}
#sv.dirty{color:var(--warn-t)}
#ro{margin-right:10px;color:var(--warn-t)}
#pos{margin-right:14px}
.hn{margin-left:10px;color:var(--dim)}
#foot .kc{margin-left:6px}
"#,
        super::theme::row_css(theme),
        // flat: accent = success, so green code would read as a heading
        if theme.look == super::theme::Look::Flat {
            ".r.cd{color:var(--fg)}\n"
        } else {
            ""
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::{AA_TEXT, ratio};

    #[test]
    fn match_current_text_reads_in_every_theme() {
        let mut n = 0;
        for name in Theme::names() {
            let t = Theme::named(name).unwrap();
            let fg = t.color("fg").unwrap();
            let bg = match_current_bg(&t);
            assert!(
                ratio(fg, bg) >= AA_TEXT,
                "{name}: fg on current match {:.2}",
                ratio(fg, bg)
            );
            n += 1;
        }
        assert_eq!(n, 13);
    }
}
