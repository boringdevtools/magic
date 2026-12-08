//! Wrapper protocol and exit codes.
#![allow(dead_code)]

use std::io::{self, Write};

use super::crypt::CryptError;

/// What the calling shell wrapper supports.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Wrap {
    V2,
    Stale,
    Tty,
}

/// `env` is the value of `MAGIC_EE_WRAP`; a tty on stdout means no wrapper at all.
pub fn wrap_state(env: Option<&str>, stdout_tty: bool) -> Wrap {
    if stdout_tty {
        Wrap::Tty
    } else if env == Some("2") {
        Wrap::V2
    } else {
        Wrap::Stale
    }
}

/// One line for old `eval "$(…)"` wrappers: message on stderr, then `false`.
/// The text sits in single quotes, so nothing in it is expanded.
pub const STALE_LINE: &str = "echo 'ee: this shell has an old ee wrapper; re-run your magic init line (bash/zsh: eval \"$(magic init bash)\" or zsh; fish: magic init fish | source) or open a new shell' >&2; false";

/// Writes the whole body with one `write_all`, then flushes.
pub fn emit(body: &[u8], out: &mut impl Write) -> io::Result<()> {
    out.write_all(body)?;
    out.flush()
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Exit {
    Ok,
    Error,
    Usage,
    Locked,
    Integrity,
}

impl Exit {
    pub fn code(self) -> i32 {
        match self {
            Exit::Ok => 0,
            Exit::Error => 1,
            Exit::Usage => 2,
            Exit::Locked => 3,
            Exit::Integrity => 4,
        }
    }
}

#[derive(Debug)]
pub struct EeError {
    pub code: Exit,
    pub msg: String,
}

impl EeError {
    pub fn new(code: Exit, msg: impl Into<String>) -> Self {
        Self {
            code,
            msg: msg.into(),
        }
    }
}

impl From<CryptError> for EeError {
    fn from(e: CryptError) -> Self {
        let msg = match e {
            CryptError::TooLarge => "file too large",
            CryptError::Decrypt => "cannot decrypt: wrong key or file modified or damaged",
            CryptError::Damaged => "file modified or damaged",
            CryptError::WorkFactor => "file asks for too much work; refusing",
            CryptError::NoInnerLine => "file has no name header; modified or damaged",
            CryptError::Name { .. } => "file name does not match its content; modified or moved",
        };
        let code = match e {
            CryptError::TooLarge => Exit::Error,
            _ => Exit::Integrity,
        };
        EeError::new(code, msg)
    }
}

impl From<io::Error> for EeError {
    fn from(e: io::Error) -> Self {
        EeError::new(Exit::Error, e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_state_cases() {
        assert_eq!(wrap_state(Some("2"), false), Wrap::V2);
        assert_eq!(wrap_state(None, false), Wrap::Stale);
        assert_eq!(wrap_state(Some("1"), false), Wrap::Stale);
        assert_eq!(wrap_state(Some("2"), true), Wrap::Tty);
        assert_eq!(wrap_state(None, true), Wrap::Tty);
    }

    #[test]
    fn stale_line_is_one_line_and_fails() {
        assert!(!STALE_LINE.contains('\n'));
        assert!(STALE_LINE.ends_with("; false"));
        let mut quoted = false;
        let mut outside = String::new();
        for c in STALE_LINE.chars() {
            if c == '\'' {
                quoted = !quoted;
            } else if !quoted {
                outside.push(c);
            }
        }
        assert!(!quoted);
        assert!(!outside.contains("$("));
        assert!(!outside.contains('`'));
    }

    struct Counting(u32, usize);
    impl Write for Counting {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0 += 1;
            self.1 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn emit_once() {
        let mut w = Counting(0, 0);
        emit(&vec![b'a'; 100 * 1024], &mut w).unwrap();
        assert_eq!((w.0, w.1), (1, 100 * 1024));
    }

    #[test]
    fn exit_codes() {
        let c = |e: Exit| e.code();
        assert_eq!(
            [
                Exit::Ok,
                Exit::Error,
                Exit::Usage,
                Exit::Locked,
                Exit::Integrity
            ]
            .map(c),
            [0, 1, 2, 3, 4]
        );
        for e in [
            CryptError::Decrypt,
            CryptError::Damaged,
            CryptError::WorkFactor,
            CryptError::NoInnerLine,
            CryptError::Name { found: "x".into() },
        ] {
            assert_eq!(EeError::from(e).code, Exit::Integrity);
        }
    }
}
