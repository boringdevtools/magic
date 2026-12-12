//! Blitz view: theme (CSS for the panel document).
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md). Own tokens instead of `cascivo_html::stylesheet`
//! (the palette needs ~40 rules; the full theme sheet costs style time on every resolve).

/// Panel size in CSS px; the shell paints it as its own document (spike T0.4 section 3).
pub const PANEL_W: u32 = 720;
pub const PANEL_H: u32 = 460;
/// Row heights in CSS px; `rows::window` uses the same numbers.
pub const ROW_H: f32 = 44.0;
pub const SECTION_H: f32 = 22.0;
/// Height of the list area (8 plain rows).
pub const LIST_H: f32 = 352.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

impl Theme {
    pub fn parse(s: &str) -> Theme {
        if s.eq_ignore_ascii_case("light") {
            Theme::Light
        } else {
            Theme::Dark
        }
    }
}

const DARK: &str = "--bg:#1b1d23;--bg2:#252830;--sel:#33384a;--fg:#e6e8ee;--dim:#9096a6;--line:#343846;\
--accent:#7aa2f7;--ok:#9ece6a;--warn:#e0af68;--bad:#f7768e;--info:#7dcfff;";
const LIGHT: &str = "--bg:#fbfbfd;--bg2:#eef0f5;--sel:#dde3f5;--fg:#1d2029;--dim:#6a7083;--line:#d6d9e2;\
--accent:#3b62d0;--ok:#3d8a2a;--warn:#a8680c;--bad:#c7243f;--info:#157bb5;";

pub fn css(theme: Theme) -> String {
    let vars = match theme {
        Theme::Dark => DARK,
        Theme::Light => LIGHT,
    };
    format!(
        ":root{{{vars}}}\n{}",
        r#"
html,body{margin:0;padding:0;background:transparent;font-family:sans-serif;font-size:15px;color:var(--fg)}
.off{display:none}
#panel{box-sizing:border-box;width:720px;height:460px;margin:0;background:var(--bg);border:1px solid var(--line);border-radius:12px;overflow:hidden;display:flex;flex-direction:column}
#bar{display:flex;flex-direction:row;align-items:center;height:56px;padding:0 18px;border-bottom:1px solid var(--line);font-size:18px}
#chip{background:var(--bg2);color:var(--accent);border-radius:6px;padding:2px 8px;margin-right:10px;font-size:14px}
#caret{width:2px;height:22px;background:var(--accent)}
#ph{color:var(--dim);margin-left:2px}
#body{flex:1;overflow:hidden}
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
.pane{padding:16px 22px}
#p-title,#d-title{font-size:16px;font-weight:700;margin-bottom:6px}
#p-step{font-size:12px;color:var(--dim)}
#p-label{margin:10px 0;color:var(--fg)}
#p-err{color:var(--bad);margin-bottom:8px}
.ch{box-sizing:border-box;padding:0 10px;height:34px;line-height:34px;border-radius:6px}
.ch.sel{background:var(--sel)}
#d-body{overflow:hidden;line-height:1.45}
#d-body h1,#d-body h2,#d-body h3{margin:8px 0 4px}
#d-body p{margin:6px 0}
#d-body code{background:var(--bg2);border-radius:4px;padding:0 4px}
#d-body a{color:var(--accent)}
#d-body.plain{white-space:pre-wrap}
#foot{display:flex;flex-direction:row;align-items:center;justify-content:space-between;height:30px;padding:0 18px;border-top:1px solid var(--line);font-size:12px;color:var(--dim)}
#toast.ok{color:var(--ok)}#toast.warn{color:var(--warn)}#toast.bad{color:var(--bad)}#toast.info{color:var(--info)}
"#
    )
}
