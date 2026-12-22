//! Theme-derived styles (cascivo theme, like `magic`'s TUIs).

use crate::hl::Tok;
use cascivo_tui::{Role, Theme, theme::ColorDepth};
use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy)]
pub struct Styles {
    pub fg: Style,
    pub muted: Style,
    pub bold: Style,
    /// Selected tree row, tree focused.
    pub sel: Style,
    /// Selected tree row, tree not focused.
    pub sel_dim: Style,
    pub status: Style,
    pub warn: Style,
    pub ok: Style,
    pub danger: Style,
    pub accent: Style,
    theme: Option<[Color; 6]>,
}

impl Styles {
    pub fn from_theme(t: &Theme) -> Self {
        let c = |r| t.color(r);
        let bold = Style::new().add_modifier(Modifier::BOLD);
        let none = t.depth() == ColorDepth::None;
        Styles {
            fg: Style::new(),
            muted: Style::new().fg(c(Role::Muted)),
            bold,
            sel: if none {
                bold.add_modifier(Modifier::REVERSED)
            } else {
                bold.fg(c(Role::AccentFg)).bg(c(Role::Accent))
            },
            sel_dim: if none {
                Style::new().add_modifier(Modifier::UNDERLINED)
            } else {
                Style::new().bg(c(Role::Selection))
            },
            status: if none {
                Style::new().add_modifier(Modifier::REVERSED)
            } else {
                Style::new().fg(c(Role::Fg)).bg(c(Role::Surface2))
            },
            warn: Style::new().fg(c(Role::Warning)),
            ok: Style::new().fg(c(Role::Success)),
            danger: Style::new().fg(c(Role::Danger)),
            accent: Style::new().fg(c(Role::Accent)),
            theme: (!none).then(|| {
                [
                    c(Role::Accent),
                    c(Role::Info),
                    c(Role::Success),
                    c(Role::Warning),
                    c(Role::Muted),
                    c(Role::Fg),
                ]
            }),
        }
    }

    /// `CASCIVO_THEME` + colour depth from the environment.
    pub fn from_env() -> Self {
        let t = std::env::var("CASCIVO_THEME")
            .ok()
            .and_then(|n| Theme::by_name(&n).cloned())
            .unwrap_or_default()
            .quantize(ColorDepth::from_env());
        Self::from_theme(&t)
    }

    pub fn tok(&self, tok: Tok) -> Style {
        let Some([accent, info, ok, warn, muted, fg]) = self.theme else {
            return match tok {
                Tok::Keyword | Tok::Tag => self.bold,
                Tok::Comment => Style::new().add_modifier(Modifier::DIM),
                _ => Style::new(),
            };
        };
        let color = match tok {
            Tok::Plain => return Style::new(),
            Tok::Keyword | Tok::Tag => accent,
            Tok::Type | Tok::Func | Tok::Key => info,
            Tok::String => ok,
            Tok::Number | Tok::Attr | Tok::Const => warn,
            Tok::Comment => muted,
            Tok::Punct => fg,
        };
        Style::new().fg(color)
    }
}
