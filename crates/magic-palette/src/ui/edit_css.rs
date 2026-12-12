//! CSS of the built-in editor (theme variables). Owner: E2.1 (S2).
//!
//! Monospace grid: rows are fixed height and `white-space: pre`, so the caret and the selection
//! are inline spans and no font metric is needed to place them. The row rules of the switcher
//! overlay repeat the palette list's (`theme::css`) so `ui/rows.rs` markup looks the same.

use super::theme::Theme;

/// Row height in CSS px (the grid's line height).
pub const ROW_H: f32 = 20.0;
/// Text area padding in CSS px.
pub const PAD_X: f32 = 14.0;
pub const PAD_Y: f32 = 10.0;
/// Monospace font size in CSS px.
pub const FONT_PX: f32 = 14.0;
/// Height of the status line in CSS px.
pub const FOOT_H: f32 = 26.0;
/// Width reserved at the right for the scroll thumb in CSS px.
pub const THUMB_W: f32 = 6.0;

const DARK: &str = "--bg:#1b1d23;--bg2:#252830;--sel:#33384a;--fg:#e6e8ee;--dim:#9096a6;--line:#343846;\
--accent:#7aa2f7;--ok:#9ece6a;--warn:#e0af68;--bad:#f7768e;--info:#7dcfff;--hit:#4a4226;--hitc:#8a6d1c;";
const LIGHT: &str = "--bg:#fbfbfd;--bg2:#eef0f5;--sel:#dde3f5;--fg:#1d2029;--dim:#6a7083;--line:#d6d9e2;\
--accent:#3b62d0;--ok:#3d8a2a;--warn:#a8680c;--bad:#c7243f;--info:#157bb5;--hit:#f5e7b0;--hitc:#f0c040;";

pub fn css(theme: Theme) -> String {
    let vars = match theme {
        Theme::Dark => DARK,
        Theme::Light => LIGHT,
    };
    format!(
        ":root{{{vars}}}\n{}",
        r#"
html,body{margin:0;padding:0;background:var(--bg);color:var(--fg);font-family:sans-serif;font-size:14px}
.off,#fb.off,#sw.off,#thumb.off,#ph.off{display:none}
#ed{position:relative;display:flex;flex-direction:column;overflow:hidden;background:var(--bg)}
#main{position:relative;flex:1;overflow:hidden}
#rows{position:absolute;left:14px;top:10px;right:20px;bottom:0;overflow:hidden;font-family:monospace;font-size:14px}
.r{height:20px;line-height:20px;white-space:pre;overflow:hidden}
.r span{white-space:pre}
.r .s{background:var(--sel)}
.r .m{background:var(--hit)}
.r .mc{background:var(--hitc);color:var(--fg)}
.r .p{text-decoration:underline}
.r .c{display:inline-block;width:0;height:18px;border-left:2px solid var(--accent);margin-right:-2px;vertical-align:top}
.r.h1{color:var(--accent);font-weight:700}
.r.h2{color:var(--accent);font-weight:700}
.r.h3{color:var(--info);font-weight:700}
.r.li{color:var(--fg)}
.r.q{color:var(--dim)}
.r.f{color:var(--dim)}
.r.cd{color:var(--ok)}
#probe{position:absolute;left:0;top:0;visibility:hidden;white-space:pre;font-family:monospace;font-size:14px}
#ph{position:absolute;left:14px;top:10px;height:20px;line-height:20px;color:var(--dim);font-family:monospace;font-size:14px}
#thumb{position:absolute;right:2px;width:6px;border-radius:3px;background:var(--line)}
#fb{position:absolute;right:16px;top:6px;display:flex;flex-direction:row;align-items:center;padding:3px 10px;background:var(--bg2);border:1px solid var(--line);border-radius:6px;font-size:13px}
#fq{min-width:120px;color:var(--fg)}
#fn{margin-left:10px;color:var(--dim)}
#sw{position:absolute;left:10%;right:10%;top:24px;height:352px;overflow:hidden;background:var(--bg);border:1px solid var(--line);border-radius:10px}
#foot{box-sizing:border-box;display:flex;flex-direction:row;align-items:center;justify-content:space-between;height:26px;padding:0 14px;border-top:1px solid var(--line);font-size:12px;color:var(--dim)}
#ro{color:var(--warn)}
.row{box-sizing:border-box;padding:0 10px}
.row.sel{background:var(--sel)}
.row .sec{height:22px;line-height:22px;padding:0 8px;font-size:12px;color:var(--dim);text-transform:uppercase}
.row .main{display:flex;flex-direction:row;align-items:center;height:44px;padding:0 8px}
.row .ico{width:26px;color:var(--dim)}
.row .col{flex:1;display:flex;flex-direction:column;overflow:hidden}
.row .t{white-space:nowrap;overflow:hidden}
.row .t b{color:var(--accent);font-weight:700}
.row .s{font-size:12px;color:var(--dim);white-space:nowrap;overflow:hidden}
.row.bad .t{color:var(--bad)}
.row .bdg{font-size:12px;border-radius:4px;padding:1px 6px;margin-left:8px;background:var(--bg2)}
.bdg.ok{color:var(--ok)}.bdg.warn{color:var(--warn)}.bdg.bad{color:var(--bad)}.bdg.info{color:var(--info)}
.row .hint{font-size:12px;color:var(--dim);margin-left:8px}
.row .chev{color:var(--dim);margin-left:8px}
"#
    )
}
