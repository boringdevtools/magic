//! OSC 7, title (T9); raw-mode guard (T6).
use std::io::{self, Write};

/// Raw mode + bracketed paste while the editor reads; cooked termios is restored on drop, before any
/// job runs.
pub struct RawGuard;

impl RawGuard {
    pub fn new() -> io::Result<RawGuard> {
        crossterm::terminal::enable_raw_mode()?;
        let mut e = io::stderr();
        let _ = e.write_all(b"\x1b[?2004h").and_then(|_| e.flush());
        Ok(RawGuard)
    }
}

impl Drop for RawGuard {
    fn drop(&mut self) {
        let mut e = io::stderr();
        let _ = e.write_all(b"\x1b[?2004l").and_then(|_| e.flush());
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

/// OSC 7 `file://<host><path>`: bytes outside `A-Za-z0-9-._~/` percent-encoded.
pub fn osc7(host: &str, path: &str) -> String {
    let mut s = format!("\x1b]7;file://{host}");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s.push_str("\x1b\\");
    s
}

/// Window title (OSC 2); control characters dropped.
pub fn title(text: &str) -> String {
    let t: String = text.chars().filter(|c| !c.is_control()).collect();
    format!("\x1b]2;{t}\x1b\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc7_and_title() {
        assert_eq!(osc7("h", "/tmp/a b"), "\x1b]7;file://h/tmp/a%20b\x1b\\");
        assert_eq!(osc7("h", "/é%"), "\x1b]7;file://h/%C3%A9%25\x1b\\");
        assert_eq!(title("msh: ~/x\x07"), "\x1b]2;msh: ~/x\x1b\\");
    }
}
