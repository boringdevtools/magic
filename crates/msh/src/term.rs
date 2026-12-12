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
