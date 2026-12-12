//! T6 line editor through a pty (24×40): run, history, suggestion, resize, paste, Ctrl-L, Ctrl-R,
//! multi-row buffer, cooked termios for jobs.
use crate::pty::Pty;
use std::time::{Duration, Instant};

const T: Duration = Duration::from_secs(10);

struct Ed {
    p: Pty,
    state: tempfile::TempDir,
}

impl Ed {
    fn start() -> Option<Ed> {
        Ed::start_with_history(&[])
    }

    fn start_with_history(lines: &[&str]) -> Option<Ed> {
        let state = tempfile::tempdir().unwrap();
        if !lines.is_empty() {
            let dir = state.path().join("magic/msh");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("history"), lines.join("\n") + "\n").unwrap();
        }
        let env = [
            ("MSH_CONFIG", crate::pty::plain_config()),
            ("MSH_NO_ATUIN", "1"),
            ("TERM", "xterm"),
            ("XDG_STATE_HOME", state.path().to_str().unwrap()),
        ];
        let p = Pty::spawn(&[], &env, 24, 40)?;
        let e = Ed { p, state };
        e.until(0, "msh❯ ");
        Some(e)
    }

    fn len(&self) -> usize {
        self.p.output().len()
    }

    /// Wait for `needle` in the output after byte `from`.
    #[track_caller]
    fn until(&self, from: usize, needle: &str) {
        let start = Instant::now();
        while !self.p.output()[from..].contains(needle) {
            assert!(
                start.elapsed() < T,
                "waiting for {needle:?}; got {:?}",
                &self.p.output()[from..]
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Send keys, then wait for `needle` in the output they cause.
    #[track_caller]
    fn keys(&mut self, b: &[u8], needle: &str) {
        let n = self.len();
        self.p.send(b);
        self.until(n, needle);
    }

    /// Send a line ending in Enter, wait for `needle` and the next prompt after it.
    #[track_caller]
    fn line(&mut self, b: &[u8], needle: &str) {
        let n = self.len();
        self.p.send(b);
        let start = Instant::now();
        loop {
            let o = self.p.output();
            if o[n..]
                .find(needle)
                .is_some_and(|i| o[n + i..].contains("msh❯ "))
            {
                return;
            }
            assert!(
                start.elapsed() < T,
                "waiting for {needle:?}; got {:?}",
                &o[n..]
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait until the screen model shows `row` somewhere.
    #[track_caller]
    fn screen_has(&self, row: &str) -> Vec<String> {
        let start = Instant::now();
        loop {
            let rows = self.p.screen().rows();
            if rows.iter().any(|r| r == row) {
                return rows;
            }
            assert!(start.elapsed() < T, "no row {row:?} in {rows:#?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn editor_runs_and_recalls() {
    let Some(mut e) = Ed::start() else { return };
    e.line(b"echo hi\r", "hi\r\n");
    let n = e.len();
    e.p.send(b"\x1b[A"); // Up
    e.until(n, "echo hi");
    e.line(b"\r", "hi\r\n");
    // suggestion: `ec` shows `ho hi` dim, Right accepts
    let n = e.len();
    e.p.send(b"ec");
    e.until(n, "\x1b[2mho hi");
    e.keys(b"\x1b[C\r", "hi\r\n");
    let hist = std::fs::read_to_string(e.state.path().join("magic/msh/history")).unwrap();
    assert_eq!(hist, "echo hi\n", "consecutive duplicates are not saved");
}

#[test]
fn editor_resize_mid_line() {
    let Some(mut e) = Ed::start() else { return };
    let n = e.len();
    e.p.send(b"echo 1234567890 abcdefghij xyz");
    e.until(n, "xyz");
    std::thread::sleep(Duration::from_millis(100));
    e.p.resize(24, 20);
    let rows = e.screen_has("msh❯ echo 1234567890");
    let i = rows
        .iter()
        .position(|r| r == "msh❯ echo 1234567890")
        .unwrap();
    assert_eq!(rows[i + 1], " abcdefghij xyz", "{rows:#?}");
    assert!(rows[i + 2..].iter().all(|r| r.is_empty()), "{rows:#?}");
    assert_eq!(e.p.screen().cursor(), (i + 1, 15));
    e.keys(b"\r", "1234567890 abcdefghij xyz\r\n");
}

#[test]
fn editor_paste_multi_row_and_enter_runs_both() {
    let Some(mut e) = Ed::start() else { return };
    let n = e.len();
    e.p.send(b"\x1b[200~echo a\necho b\x1b[201~");
    e.until(n, "echo b");
    let rows = e.screen_has("msh❯ echo a");
    assert!(rows.iter().any(|r| r == "> echo b"), "{rows:#?}");
    e.keys(b"\r", "b\r\n");
    assert!(e.p.output()[n..].contains("a\r\nb\r\n"));
}

#[test]
fn editor_incomplete_enter_continues() {
    let Some(mut e) = Ed::start() else { return };
    e.keys(b"echo \"x\r", "> ");
    e.keys(b"y\"\r", "x\r\ny\r\n");
}

#[test]
fn editor_ctrl_l_clears() {
    let Some(mut e) = Ed::start() else { return };
    e.line(b"echo one\r", "one\r\n");
    e.keys(b"ls\x0c", "\x1b[2J");
    std::thread::sleep(Duration::from_millis(100));
    let rows = e.p.screen().rows();
    assert_eq!(rows[0], "msh❯ ls", "{rows:#?}");
    assert!(!rows.iter().any(|r| r.contains("one")));
}

#[test]
fn editor_ctrl_r_search() {
    let Some(mut e) = Ed::start_with_history(&["echo pushed", "ls", "echo pulled"]) else {
        return;
    };
    let n = e.len();
    e.p.send(b"\x12pu");
    e.until(n, "bck-i-search");
    e.screen_has("bck-i-search: pu_");
    e.screen_has("msh❯ echo pulled");
    e.p.send(b"\x12s");
    e.screen_has("msh❯ echo pushed");
    e.p.send(b"\r"); // accept into the buffer
    std::thread::sleep(Duration::from_millis(100));
    e.line(b"\r", "pushed\r\n");
    // Esc keeps the buffer as it was
    let n = e.len();
    e.p.send(b"echo kept\x12pu\x1b");
    e.until(n, "bck-i-search");
    std::thread::sleep(Duration::from_millis(200));
    e.keys(b"\r", "kept\r\n");
}

#[test]
fn editor_jobs_get_cooked_termios() {
    let Some(mut e) = Ed::start() else { return };
    let n = e.len();
    e.p.send(b"stty -a\r");
    e.until(n, "msh❯ ");
    let out = e.p.output()[n..].to_string();
    assert!(out.contains(" icanon") && !out.contains("-icanon"), "{out}");
    assert!(out.contains(" echo ") && !out.contains("-echo "), "{out}");
}

#[test]
fn editor_exit_at_prompt() {
    let env = [
        ("MSH_CONFIG", crate::pty::plain_config()),
        ("MSH_NO_ATUIN", "1"),
        ("MSH_EXIT_AT_PROMPT", "1"),
        ("XDG_STATE_HOME", "/nonexistent"),
    ];
    let Some(mut p) = Pty::spawn(&[], &env, 24, 40) else {
        return;
    };
    assert!(p.wait().success());
    p.expect("msh❯ ", T).unwrap(); // the reader thread may lag behind the exit
}

#[test]
fn editor_full_row_submit_has_no_blank_row() {
    let Some(mut e) = Ed::start() else { return };
    // `msh❯ ` (5) + 35 chars = one full 40-column row
    let line = format!("echo {}", "w".repeat(30));
    e.line(
        format!("{line}\r").as_bytes(),
        &format!("{}\r\n", "w".repeat(30)),
    );
    let rows = e.p.screen().rows();
    let i = rows
        .iter()
        .position(|r| *r == format!("msh❯ {line}"))
        .unwrap();
    assert_eq!(rows[i + 1], "w".repeat(30), "{rows:#?}");
}
