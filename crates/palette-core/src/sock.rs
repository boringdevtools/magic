//! Socket line protocol (`<cmd> [args…] <sent_at_ms>\n` → `ok` | `err <text>`), the daemon side
//! (bind, stale socket handling, one request per connection) and the client side (send).
//!
//! Owner: T1.3 (docs/plans/palette-3-plan.md). Unix only: elsewhere every entry point fails
//! with `Unsupported` (no named pipe, plan section 7).

use std::fmt;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Longest request line the daemon reads.
pub const LINE_MAX: usize = 1024;

/// What a client can ask the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Toggle,
    Show,
    Hide,
    Quit,
    /// `<plugin>.<view>`.
    Open(String),
    /// Edit a file in the built-in editor: absolute UTF-8 path, window title (empty = none),
    /// `wait` = reply only when the window closes.
    Edit {
        path: String,
        title: Option<String>,
        wait: bool,
    },
    /// Re-read `palette.toml` (theme) now; the daemon's own watcher sends it too.
    Reload,
    /// One key as the shell would deliver it (`enter`, `ctrl+k`, `a`; scripts and tests).
    Key(String),
    /// Paint the palette panel into a PNG at this absolute path (headless screenshots).
    Shot(String),
}

/// One parsed request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub cmd: Cmd,
    /// Wall clock of the client when it wrote the line (ms since the epoch).
    pub sent_at_ms: u64,
}

impl Request {
    /// Milliseconds since the client sent the line (0 when the clocks disagree).
    pub fn latency_ms(&self) -> u64 {
        now_ms().saturating_sub(self.sent_at_ms)
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl Cmd {
    /// The request line, with newline.
    pub fn line(&self, sent_at_ms: u64) -> String {
        match self {
            Cmd::Toggle => format!("toggle {sent_at_ms}\n"),
            Cmd::Show => format!("show {sent_at_ms}\n"),
            Cmd::Hide => format!("hide {sent_at_ms}\n"),
            Cmd::Quit => format!("quit {sent_at_ms}\n"),
            Cmd::Open(v) => format!("open {v} {sent_at_ms}\n"),
            Cmd::Edit { path, title, wait } => {
                let flags = if *wait { "w" } else { "-" };
                let title = match title.as_deref() {
                    Some(t) if !t.is_empty() => format!(" {}", escape(t)),
                    _ => String::new(),
                };
                format!("edit {flags} {}{title} {sent_at_ms}\n", escape(path))
            }
            Cmd::Reload => format!("reload {sent_at_ms}\n"),
            Cmd::Key(k) => format!("key {} {sent_at_ms}\n", escape(k)),
            Cmd::Shot(p) => format!("shot {} {sent_at_ms}\n", escape(p)),
        }
    }
}

/// Parse a request line (newline optional). `Err` is the text of the `err` reply.
pub fn parse_line(line: &str) -> Result<Request, String> {
    let mut parts = line.trim_end_matches(['\n', '\r']).split(' ');
    let name = parts.next().unwrap_or("");
    let rest: Vec<&str> = parts.collect();
    let (ms, args) = match rest.split_last() {
        Some((last, args)) => (
            last.parse::<u64>()
                .map_err(|_| format!("bad timestamp {last:?}"))?,
            args,
        ),
        None => return Err("missing timestamp".into()),
    };
    let none = |c: Cmd| {
        if args.is_empty() {
            Ok(c)
        } else {
            Err(format!("{name} takes no arguments"))
        }
    };
    let cmd = match name {
        "toggle" => none(Cmd::Toggle)?,
        "show" => none(Cmd::Show)?,
        "hide" => none(Cmd::Hide)?,
        "quit" => none(Cmd::Quit)?,
        "open" => match args {
            [v] if valid_view(v) => Cmd::Open((*v).to_string()),
            [v] => return Err(format!("bad view {v:?}")),
            _ => return Err("open wants one view".into()),
        },
        "edit" => {
            let (flags, path, title) = match args {
                [f, p] => (*f, *p, None),
                [f, p, t] => (*f, *p, Some(unescape(t)?).filter(|t| !t.is_empty())),
                _ => return Err("edit wants flags, a path and an optional title".into()),
            };
            let wait = match flags {
                "-" => false,
                "w" => true,
                _ => return Err(format!("bad edit flags {flags:?}")),
            };
            let path = unescape(path)?;
            if !path.starts_with('/') {
                return Err(format!("path {path:?} is not absolute"));
            }
            Cmd::Edit { path, title, wait }
        }
        "reload" => none(Cmd::Reload)?,
        "key" => match args {
            [k] => {
                let k = unescape(k)?;
                if k.is_empty() {
                    return Err("empty key".into());
                }
                Cmd::Key(k)
            }
            _ => return Err("key wants one key".into()),
        },
        "shot" => match args {
            [p] => {
                let p = unescape(p)?;
                if !p.starts_with('/') {
                    return Err(format!("path {p:?} is not absolute"));
                }
                Cmd::Shot(p)
            }
            _ => return Err("shot wants one path".into()),
        },
        "" => return Err("empty request".into()),
        other => return Err(format!("unknown command {other:?}")),
    };
    Ok(Request {
        cmd,
        sent_at_ms: ms,
    })
}

/// `%XX` for `%`, space and ASCII control bytes, so a field never contains a separator.
/// Decoding takes exactly two hex digits (either case).
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '%' || c == ' ' || c.is_ascii_control() {
            out.push_str(&format!("%{:02X}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

fn unescape(s: &str) -> Result<String, String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s
                .get(i + 1..i + 3)
                .filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| format!("bad escape in {s:?}"))?;
            out.push(hex);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| format!("{s:?} is not UTF-8"))
}

/// `<plugin>.<view>`: `[a-z0-9-]+\.[a-z0-9-]+`.
fn valid_view(v: &str) -> bool {
    let ok = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    };
    matches!(v.split_once('.'), Some((p, w)) if ok(p) && ok(w))
}

/// The daemon's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Ok,
    Err(String),
}

impl Reply {
    pub fn line(&self) -> String {
        match self {
            Reply::Ok => "ok\n".into(),
            Reply::Err(t) => format!("err {}\n", t.replace('\n', " ")),
        }
    }

    pub fn parse(line: &str) -> Reply {
        let l = line.trim_end_matches(['\n', '\r']);
        match l {
            "ok" => Reply::Ok,
            _ => Reply::Err(l.strip_prefix("err ").unwrap_or(l).to_string()),
        }
    }
}

/// Why a send failed.
#[derive(Debug)]
pub enum SendError {
    /// Nothing listens (no socket file, or a stale one): the caller may start the daemon.
    NoDaemon,
    Io(io::Error),
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SendError::NoDaemon => f.write_str("the palette daemon is not running"),
            SendError::Io(e) => write!(f, "palette socket: {e}"),
        }
    }
}

impl std::error::Error for SendError {}

#[cfg(unix)]
pub use unix::*;

#[cfg(unix)]
mod unix {
    use std::fs;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::Duration;

    use super::*;

    const IO_TIMEOUT: Duration = Duration::from_secs(2);

    /// Result of [`bind`].
    #[derive(Debug)]
    pub enum Bound {
        Listener(UnixListener),
        /// Another daemon answers on the socket: the caller exits 0.
        AlreadyRunning,
    }

    /// Create the socket's directory (0700) and bind the socket (0600). A stale socket file
    /// (nothing accepts) is unlinked; a live one means a daemon already runs.
    pub fn bind(path: &Path) -> io::Result<Bound> {
        if let Some(dir) = path.parent() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
            // A dir someone else made first (e.g. /tmp/magic-<uid>), or a symlink: refuse.
            let meta = fs::symlink_metadata(dir)?;
            if !meta.is_dir() || meta.uid() != nix::unistd::geteuid().as_raw() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("{} is not a directory owned by you", dir.display()),
                ));
            }
            // An existing dir (e.g. /tmp/magic-<uid>) must not stay open to others.
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 != 0 && dir.starts_with(std::env::temp_dir()) {
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            }
        }
        for _ in 0..2 {
            match UnixListener::bind(path) {
                Ok(l) => {
                    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
                    return Ok(Bound::Listener(l));
                }
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => match UnixStream::connect(path) {
                    Ok(_) => return Ok(Bound::AlreadyRunning),
                    Err(c)
                        if matches!(
                            c.kind(),
                            io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                        ) =>
                    {
                        // Stale: nobody accepts. Unlink and bind again.
                        match fs::remove_file(path) {
                            Ok(()) => {}
                            Err(r) if r.kind() == io::ErrorKind::NotFound => {}
                            Err(r) => return Err(r),
                        }
                    }
                    Err(c) => return Err(c),
                },
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "palette socket is busy",
        ))
    }

    /// Read one request line from `stream`, let `f` handle it, write the reply.
    /// A bad line gets `err <text>` without calling `f`.
    pub fn handle(stream: UnixStream, f: impl FnOnce(Request) -> Reply) -> io::Result<()> {
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        let mut line = String::new();
        BufReader::new((&stream).take(LINE_MAX as u64)).read_line(&mut line)?;
        let reply = match parse_line(&line) {
            Ok(r) => f(r),
            Err(e) => Reply::Err(e),
        };
        (&stream).write_all(reply.line().as_bytes())
    }

    /// Send `cmd` and wait for the reply.
    pub fn send(path: &Path, cmd: &Cmd) -> Result<Reply, SendError> {
        let mut s = UnixStream::connect(path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => SendError::NoDaemon,
            _ => SendError::Io(e),
        })?;
        let io = |e| SendError::Io(e);
        s.set_read_timeout(Some(IO_TIMEOUT)).map_err(io)?;
        s.set_write_timeout(Some(IO_TIMEOUT)).map_err(io)?;
        s.write_all(cmd.line(now_ms()).as_bytes()).map_err(io)?;
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).map_err(io)?;
        if line.is_empty() {
            return Err(SendError::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the daemon closed the connection without a reply",
            )));
        }
        Ok(Reply::parse(&line))
    }
}

#[cfg(not(unix))]
pub fn send(_path: &Path, _cmd: &Cmd) -> Result<Reply, SendError> {
    Err(SendError::Io(io::Error::from(io::ErrorKind::Unsupported)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_round_trip_table() {
        let cases = [
            (Cmd::Toggle, "toggle 5\n"),
            (Cmd::Show, "show 5\n"),
            (Cmd::Hide, "hide 5\n"),
            (Cmd::Quit, "quit 5\n"),
            (
                Cmd::Open("kaihuman.braindump".into()),
                "open kaihuman.braindump 5\n",
            ),
            (
                Cmd::Edit {
                    path: "/tmp/notes.md".into(),
                    title: None,
                    wait: false,
                },
                "edit - /tmp/notes.md 5\n",
            ),
            (
                Cmd::Edit {
                    path: "/home/a b/100%\tx.md".into(),
                    title: Some("Commit message".into()),
                    wait: true,
                },
                "edit w /home/a%20b/100%25%09x.md Commit%20message 5\n",
            ),
            (
                Cmd::Edit {
                    path: "/ü/n\nl".into(),
                    title: None,
                    wait: false,
                },
                "edit - /ü/n%0Al 5\n",
            ),
            (Cmd::Reload, "reload 5\n"),
            (Cmd::Key("ctrl+k".into()), "key ctrl+k 5\n"),
            (Cmd::Key(" ".into()), "key %20 5\n"),
            (Cmd::Shot("/tmp/a b.png".into()), "shot /tmp/a%20b.png 5\n"),
        ];
        for (cmd, line) in cases {
            assert_eq!(cmd.line(5), line);
            assert_eq!(parse_line(line), Ok(Request { cmd, sent_at_ms: 5 }));
        }
        let empty = Cmd::Edit {
            path: "/a".into(),
            title: Some(String::new()),
            wait: false,
        };
        assert_eq!(empty.line(1), "edit - /a 1\n", "empty title = none");
        let double = parse_line("edit - /a  1").unwrap();
        assert!(matches!(double.cmd, Cmd::Edit { title: None, .. }));
    }

    /// Ids of modes have underscores: `magic.claude_code`.
    #[test]
    fn views_and_modes() {
        assert!(valid_view("magic.claude_code") && valid_view("kaihuman.braindump"));
        assert!(!valid_view("magic") && !valid_view("a.b.c") && !valid_view("a.b c"));
    }

    #[test]
    fn bad_lines() {
        let cases = [
            ("reload x 5", "reload takes no arguments"),
            ("key 5", "key wants one key"),
            ("shot rel.png 5", "path \"rel.png\" is not absolute"),
            ("", "missing timestamp"),
            (" 5", "empty request"),
            ("toggle", "missing timestamp"),
            ("toggle x", "bad timestamp \"x\""),
            ("toggle 1 2", "takes no arguments"),
            ("frob 1", "unknown command \"frob\""),
            ("toggle now 1", "takes no arguments"),
            ("open 1", "open wants one view"),
            ("open nodot 1", "bad view \"nodot\""),
            ("open A.b 1", "bad view"),
            ("open a.b c.d 1", "open wants one view"),
            ("edit 1", "edit wants"),
            ("edit - 1", "edit wants"),
            ("edit x /a 1", "bad edit flags"),
            ("edit - rel/a 1", "absolute"),
            ("edit - /a%2 1", "bad escape"),
            ("edit - /a%zz 1", "bad escape"),
            ("edit - /a%+f 1", "bad escape"),
            ("edit - /a%ff 1", "not UTF-8"),
            ("edit - /a t u 1", "edit wants"),
        ];
        for (line, want) in cases {
            let e = parse_line(line).unwrap_err();
            assert!(e.contains(want), "{line:?}: {e}");
        }
    }

    #[test]
    fn reply_table() {
        assert_eq!(Reply::Ok.line(), "ok\n");
        assert_eq!(Reply::Err("a\nb".into()).line(), "err a b\n");
        assert_eq!(Reply::parse("ok\n"), Reply::Ok);
        assert_eq!(Reply::parse("err nope\n"), Reply::Err("nope".into()));
        assert_eq!(Reply::parse("weird"), Reply::Err("weird".into()));
    }

    #[test]
    fn latency_is_non_negative_even_with_future_stamp() {
        let r = Request {
            cmd: Cmd::Show,
            sent_at_ms: now_ms() + 10_000,
        };
        assert_eq!(r.latency_ms(), 0);
        let r = Request {
            cmd: Cmd::Show,
            sent_at_ms: now_ms().saturating_sub(50),
        };
        assert!(r.latency_ms() >= 50);
    }

    #[cfg(unix)]
    mod unix {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;
        use std::thread;

        use super::super::*;

        fn serve(
            l: UnixListener,
            n: usize,
            f: impl Fn(Request) -> Reply + Send + 'static,
        ) -> thread::JoinHandle<()> {
            thread::spawn(move || {
                for _ in 0..n {
                    let (s, _) = l.accept().unwrap();
                    handle(s, &f).unwrap();
                }
            })
        }

        fn bound(p: &std::path::Path) -> UnixListener {
            match bind(p).unwrap() {
                Bound::Listener(l) => l,
                Bound::AlreadyRunning => panic!("busy"),
            }
        }

        #[test]
        fn dir_0700_socket_0600() {
            let t = tempfile::tempdir().unwrap();
            let p = t.path().join("run/magic/palette.sock");
            let _l = bound(&p);
            let mode =
                |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(p.parent().unwrap()), 0o700);
            assert_eq!(mode(&p), 0o600);
        }

        #[test]
        fn symlinked_dir_is_refused() {
            let t = tempfile::tempdir().unwrap();
            std::fs::create_dir(t.path().join("real")).unwrap();
            std::os::unix::fs::symlink(t.path().join("real"), t.path().join("link")).unwrap();
            let e = bind(&t.path().join("link/palette.sock")).unwrap_err();
            assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
        }

        #[test]
        fn request_reply_and_bad_line() {
            let t = tempfile::tempdir().unwrap();
            let p = t.path().join("s.sock");
            let h = serve(bound(&p), 2, |r| match r.cmd {
                Cmd::Quit => Reply::Err("no".into()),
                _ => Reply::Ok,
            });
            assert_eq!(send(&p, &Cmd::Toggle).unwrap(), Reply::Ok);
            assert_eq!(send(&p, &Cmd::Quit).unwrap(), Reply::Err("no".into()));
            h.join().unwrap();
        }

        #[test]
        fn garbage_gets_err_reply() {
            use std::io::{Read, Write};
            let t = tempfile::tempdir().unwrap();
            let p = t.path().join("s.sock");
            let h = serve(bound(&p), 1, |_| Reply::Ok);
            let mut s = std::os::unix::net::UnixStream::connect(&p).unwrap();
            s.write_all(b"hello world\n").unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            assert!(out.starts_with("err bad timestamp"), "{out}");
            h.join().unwrap();
        }

        #[test]
        fn stale_socket_is_unlinked() {
            let t = tempfile::tempdir().unwrap();
            let p = t.path().join("s.sock");
            drop(bound(&p)); // listener gone, file stays
            assert!(p.exists());
            assert!(matches!(send(&p, &Cmd::Toggle), Err(SendError::NoDaemon)));
            let l = bound(&p); // stale -> replaced
            let h = serve(l, 1, |_| Reply::Ok);
            assert_eq!(send(&p, &Cmd::Show).unwrap(), Reply::Ok);
            h.join().unwrap();
        }

        #[test]
        fn second_daemon_sees_the_first() {
            let t = tempfile::tempdir().unwrap();
            let p = t.path().join("s.sock");
            let _first = bound(&p);
            assert!(matches!(bind(&p).unwrap(), Bound::AlreadyRunning));
            assert!(p.exists(), "the live socket is left alone");
        }

        #[test]
        fn no_socket_is_no_daemon() {
            let t = tempfile::tempdir().unwrap();
            assert!(matches!(
                send(&t.path().join("none.sock"), &Cmd::Hide),
                Err(SendError::NoDaemon)
            ));
        }

        #[test]
        fn silent_daemon_times_out_instead_of_hanging() {
            let t = tempfile::tempdir().unwrap();
            let p = t.path().join("s.sock");
            let l = bound(&p);
            let h = thread::spawn(move || {
                let (_s, _) = l.accept().unwrap();
                thread::sleep(std::time::Duration::from_millis(2600));
            });
            let t0 = std::time::Instant::now();
            assert!(matches!(send(&p, &Cmd::Toggle), Err(SendError::Io(_))));
            assert!(t0.elapsed() < std::time::Duration::from_secs(4));
            h.join().unwrap();
        }
    }
}
