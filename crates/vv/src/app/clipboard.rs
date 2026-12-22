//! The system clipboard: `wl-copy`/`wl-paste`, `xclip`, `pbcopy`/`pbpaste`, else OSC 52 (copy
//! only). Nothing here blocks the UI for more than [`PASTE_WAIT`].

use super::App;
use palette_edit::MAX_TEXT;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const PASTE_WAIT: Duration = Duration::from_secs(1);

pub trait Clipboard {
    fn copy(&mut self, text: &str);
    fn paste(&mut self) -> Option<String>;
    /// An escape sequence the host must write to the terminal.
    fn take_escape(&mut self) -> Option<String> {
        None
    }
}

impl App {
    pub fn set_clipboard(&mut self, c: Box<dyn Clipboard>) {
        self.clipboard = c;
    }

    /// Write this to stdout after drawing.
    pub fn take_escape(&mut self) -> Option<String> {
        self.clipboard.take_escape()
    }
}

/// Does nothing (the default, so tests never touch the real clipboard).
pub struct Off;

impl Clipboard for Off {
    fn copy(&mut self, _: &str) {}
    fn paste(&mut self) -> Option<String> {
        None
    }
}

type Argv = &'static [&'static str];

/// Copies run in order on their own thread.
struct Tools {
    copy: mpsc::Sender<String>,
    paste: Argv,
}

impl Clipboard for Tools {
    fn copy(&mut self, text: &str) {
        let _ = self.copy.send(text.to_string());
    }

    fn paste(&mut self) -> Option<String> {
        let mut child = Command::new(self.paste[0])
            .args(&self.paste[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let out = child.stdout.take()?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = out.take(MAX_TEXT as u64 + 1).read_to_end(&mut bytes);
            let _ = tx.send(read.map(|_| bytes));
        });
        let bytes = rx.recv_timeout(PASTE_WAIT).ok().and_then(Result::ok);
        let ok = bytes.as_ref().is_some_and(|b| b.len() <= MAX_TEXT);
        if !ok {
            let _ = child.kill();
        }
        let status = child.wait().ok()?;
        let bytes = bytes.filter(|_| ok && status.success())?;
        Some(String::from_utf8(bytes).ok()?.replace("\r\n", "\n"))
    }
}

fn tools(copy: Argv, paste: Argv) -> Box<dyn Clipboard> {
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for text in rx {
            let child = Command::new(copy[0])
                .args(&copy[1..])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if let Ok(mut child) = child {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = child.wait();
            }
        }
    });
    Box::new(Tools { copy: tx, paste })
}

#[derive(Default)]
struct Osc52(Option<String>);

impl Clipboard for Osc52 {
    fn copy(&mut self, text: &str) {
        self.0 = Some(format!("\x1b]52;c;{}\x07", base64(text.as_bytes())));
    }
    fn paste(&mut self) -> Option<String> {
        None
    }
    fn take_escape(&mut self) -> Option<String> {
        self.0.take()
    }
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = c
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= c.len() {
                char::from(ABC[(n >> (18 - 6 * i)) as usize & 63])
            } else {
                '='
            });
        }
    }
    out
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// The backend for this session.
pub fn system() -> Box<dyn Clipboard> {
    let set = |v| std::env::var_os(v).is_some_and(|s| !s.is_empty());
    if set("WAYLAND_DISPLAY") && on_path("wl-copy") {
        tools(&["wl-copy"], &["wl-paste", "--no-newline"])
    } else if cfg!(target_os = "macos") && on_path("pbcopy") {
        tools(&["pbcopy"], &["pbpaste"])
    } else if set("DISPLAY") && on_path("xclip") {
        tools(
            &["xclip", "-selection", "clipboard"],
            &["xclip", "-selection", "clipboard", "-o"],
        )
    } else {
        Box::new(Osc52::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc52_queues_base64_once() {
        for (text, b64) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(text.as_bytes()), b64);
        }
        let mut c = Osc52::default();
        c.copy("hi");
        assert_eq!(c.take_escape().as_deref(), Some("\x1b]52;c;aGk=\x07"));
        assert_eq!(c.take_escape(), None);
    }
}
