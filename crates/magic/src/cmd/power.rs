//! `magic power` (`pp`): switch the power profile.
//!
//! `pp` alone opens a tiny picker; `pp <mode>` / `pp s|b|p` / `pp next` switch
//! at once; `pp status` prints the active mode. Backends, first found wins:
//! `powerprofilesctl`, the PowerProfiles D-Bus API via `busctl` (also served by
//! tuned-ppd), `tuned-adm`, macOS `pmset`.

mod backend;

use anyhow::{Result, bail};
use ratatui::crossterm::event::KeyCode;
use ratatui::text::{Line, Span};

use crate::tui::{self, Screen, Tty};
use backend::Backend;

/// The three profiles, least to most performance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Saver,
    Balanced,
    Performance,
}

pub const MODES: [Mode; 3] = [Mode::Saver, Mode::Balanced, Mode::Performance];

impl Mode {
    /// Canonical power-profiles-daemon name.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Saver => "power-saver",
            Mode::Balanced => "balanced",
            Mode::Performance => "performance",
        }
    }

    /// Parse a user word or a backend profile name.
    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "s" | "1" | "saver" | "save" | "power-saver" | "powersave" | "powersaver" | "low"
            | "eco" | "battery" => Some(Mode::Saver),
            "b" | "2" | "bal" | "balanced" | "normal" | "auto" => Some(Mode::Balanced),
            "p" | "3" | "perf" | "performance" | "high" | "max" => Some(Mode::Performance),
            _ => None,
        }
    }

    /// Next mode in `available`, wrapping; balanced if `self` is not listed.
    pub fn next(self, available: &[Mode]) -> Mode {
        match available.iter().position(|m| *m == self) {
            Some(i) => available[(i + 1) % available.len()],
            None => available.first().copied().unwrap_or(Mode::Balanced),
        }
    }
}

const USAGE: &str = "usage: pp [status|list|next|<mode>]\n  modes: power-saver (s), balanced (b), performance (p)\n  pp alone opens a picker";

pub fn run(args: Vec<String>) -> Result<()> {
    let arg = args.first().map(String::as_str);
    if matches!(arg, Some("-h" | "--help" | "help")) {
        println!("{USAGE}");
        return Ok(());
    }
    if args.len() > 1 {
        bail!("{USAGE}");
    }
    let b = Backend::detect()?;
    match arg {
        Some("status" | "get") => {
            println!("{}", b.get()?.name());
            Ok(())
        }
        Some("list") => {
            for m in b.available() {
                println!("{}", m.name());
            }
            Ok(())
        }
        Some("next" | "toggle" | "cycle") => {
            let next = b.get()?.next(&b.available());
            switch(&b, next)
        }
        Some(word) => match Mode::parse(word) {
            Some(m) => switch(&b, m),
            None => bail!("unknown mode `{word}`\n{USAGE}"),
        },
        None => match pick(&b)? {
            Some(m) => switch(&b, m),
            None => Ok(()),
        },
    }
}

fn switch(b: &Backend, m: Mode) -> Result<()> {
    if !b.available().contains(&m) {
        bail!("{} not supported by {}", m.name(), b.label());
    }
    b.set(m)?;
    println!("power: {}", m.name());
    Ok(())
}

/// Picker state: highlighted row and the active mode.
struct Picker {
    modes: Vec<Mode>,
    sel: usize,
    current: Mode,
}

enum Step {
    Stay,
    Quit,
    Pick(Mode),
}

impl Picker {
    fn new(modes: Vec<Mode>, current: Mode) -> Self {
        let sel = modes.iter().position(|m| *m == current).unwrap_or(0);
        Self {
            modes,
            sel,
            current,
        }
    }

    fn key(&mut self, code: KeyCode) -> Step {
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.sel = self.sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') if self.sel + 1 < self.modes.len() => self.sel += 1,
            KeyCode::Enter => return Step::Pick(self.modes[self.sel]),
            KeyCode::Char('q') | KeyCode::Esc => return Step::Quit,
            KeyCode::Char(c) => {
                if let Some(i) = c.to_digit(10).map(|d| d as usize)
                    && (1..=self.modes.len()).contains(&i)
                {
                    return Step::Pick(self.modes[i - 1]);
                }
                if let Some(m) = Mode::parse(&c.to_string())
                    && self.modes.contains(&m)
                {
                    return Step::Pick(m);
                }
            }
            _ => {}
        }
        Step::Stay
    }

    fn screen(&self, pal: &tui::Palette, label: &str) -> Screen {
        let rows = self
            .modes
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let mark = if *m == self.current { "●" } else { " " };
                tui::row_line(
                    pal,
                    &format!("{} {mark} {:<12}", i + 1, m.name()),
                    if *m == self.current { "  active" } else { "" },
                    i == self.sel,
                )
            })
            .collect();
        Screen {
            header: Line::from(Span::styled(format!("  power · {label}"), pal.bold)),
            rows,
            footer: "  ↑↓/1-3 pick  enter set  q quit".into(),
            cursor: None,
        }
    }
}

fn pick(b: &Backend) -> Result<Option<Mode>> {
    let mut p = Picker::new(b.available(), b.get()?);
    let mut tty = Tty::open()?;
    loop {
        tty.draw(&p.screen(&tty.pal, b.label()))?;
        let Some(k) = tui::read_key()? else { continue };
        if tui::is_ctrl(&k, 'c') {
            return Ok(None);
        }
        match p.key(k.code) {
            Step::Stay => {}
            Step::Quit => return Ok(None),
            Step::Pick(m) => return Ok(Some(m)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_short_and_long_forms() {
        assert_eq!(Mode::parse("s"), Some(Mode::Saver));
        assert_eq!(Mode::parse("power-saver"), Some(Mode::Saver));
        assert_eq!(Mode::parse("B"), Some(Mode::Balanced));
        assert_eq!(Mode::parse("perf"), Some(Mode::Performance));
        assert_eq!(Mode::parse("3"), Some(Mode::Performance));
        assert_eq!(Mode::parse("turbo"), None);
    }

    #[test]
    fn next_cycles_and_wraps() {
        assert_eq!(Mode::Saver.next(&MODES), Mode::Balanced);
        assert_eq!(Mode::Performance.next(&MODES), Mode::Saver);
        let two = [Mode::Saver, Mode::Balanced];
        assert_eq!(Mode::Balanced.next(&two), Mode::Saver);
        assert_eq!(Mode::Performance.next(&two), Mode::Saver);
    }

    #[test]
    fn picker_starts_on_current_and_handles_keys() {
        let mut p = Picker::new(MODES.to_vec(), Mode::Balanced);
        assert_eq!(p.sel, 1);
        p.key(KeyCode::Down);
        p.key(KeyCode::Down);
        assert_eq!(p.sel, 2);
        assert!(matches!(
            p.key(KeyCode::Enter),
            Step::Pick(Mode::Performance)
        ));
        assert!(matches!(p.key(KeyCode::Char('1')), Step::Pick(Mode::Saver)));
        assert!(matches!(
            p.key(KeyCode::Char('b')),
            Step::Pick(Mode::Balanced)
        ));
        assert!(matches!(p.key(KeyCode::Char('q')), Step::Quit));
        assert!(matches!(p.key(KeyCode::Char('9')), Step::Stay));
    }
}
