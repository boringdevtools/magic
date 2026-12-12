//! T5 job control through a pty (the round-2 spike list, shell-2-eval.md 3, as CI tests).
use crate::pty::Pty;
use std::time::Duration;

const T: Duration = Duration::from_secs(10);
const PROMPT: &str = "msh❯ ";

struct Sh {
    p: Pty,
    prompts: usize,
    _state: tempfile::TempDir, // history file stays out of $HOME
}

impl Sh {
    fn start() -> Option<Sh> {
        let state = tempfile::tempdir().unwrap();
        let env = [
            ("MSH_CONFIG", crate::pty::plain_config()),
            ("MSH_NO_ATUIN", "1"),
            ("TERM", "xterm"),
            ("XDG_STATE_HOME", state.path().to_str().unwrap()),
        ];
        let p = Pty::spawn(&[], &env, 24, 80)?;
        let mut s = Sh {
            p,
            prompts: 0,
            _state: state,
        };
        s.prompt();
        Some(s)
    }

    /// Wait for the next prompt.
    #[track_caller]
    fn prompt(&mut self) {
        self.prompts += 1;
        self.wait_count(PROMPT, self.prompts);
    }

    #[track_caller]
    fn wait_count(&self, needle: &str, n: usize) {
        let start = std::time::Instant::now();
        while self.p.output().matches(needle).count() < n {
            assert!(
                start.elapsed() < T,
                "waiting for {n}x {needle:?}; got {:?}",
                self.p.output()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Type a line and wait for the prompt after it.
    #[track_caller]
    fn line(&mut self, l: &str) {
        self.p.send(format!("{l}\r").as_bytes());
        self.prompt();
    }

    #[track_caller]
    fn expect(&self, s: &str) {
        self.p.expect(s, T).unwrap();
    }

    fn send(&mut self, b: &[u8]) {
        self.p.send(b);
    }

    /// Output after the last prompt so far.
    fn tail(&self) -> String {
        let o = self.p.output();
        o.rsplit(PROMPT).nth(1).unwrap_or_default().to_string()
    }
}

/// Give a just-started foreground job time to read the tty.
fn settle() {
    std::thread::sleep(Duration::from_millis(300));
}

#[test]
fn jobs_child_signal_state() {
    let Some(mut s) = Sh::start() else { return };
    s.line("grep Sig /proc/self/status");
    let out = s.tail();
    let field = |name: &str| {
        let l = out
            .lines()
            .find(|l| l.starts_with(name))
            .unwrap_or_else(|| panic!("{name} in {out:?}"));
        u64::from_str_radix(l.split_whitespace().nth(1).unwrap(), 16).unwrap()
    };
    assert_eq!(field("SigBlk:"), 0, "{out}");
    let ign = field("SigIgn:");
    for sig in [2, 20, 21, 22] {
        assert_eq!(ign & (1 << (sig - 1)), 0, "signal {sig} ignored: {out}");
    }
}

#[test]
fn jobs_stop_fg_interrupt() {
    let Some(mut s) = Sh::start() else { return };
    s.send(b"sleep 100\r");
    settle();
    s.send(b"\x1a");
    s.expect("[1]+ stopped  sleep 100");
    s.prompt();
    s.line("jobs");
    assert!(s.tail().contains("[1]+ stopped  sleep 100"), "{}", s.tail());
    s.send(b"fg\r");
    settle();
    s.send(b"\x03");
    s.prompt();
    s.line("echo st=$?");
    assert!(s.tail().contains("st=130"), "{}", s.tail());
    s.line("jobs");
    assert!(!s.tail().contains("sleep"), "{}", s.tail());
}

#[test]
fn jobs_cat_stop_fg_eof() {
    let Some(mut s) = Sh::start() else { return };
    s.send(b"cat\r");
    settle();
    s.send(b"one\r");
    s.wait_count("one", 2);
    s.send(b"\x1a");
    s.expect("stopped  cat");
    s.prompt();
    s.send(b"fg\r");
    settle();
    s.send(b"two\r");
    s.wait_count("two", 2);
    s.send(b"\x04");
    s.prompt();
    s.line("echo st=$?");
    assert!(s.tail().contains("st=0"), "{}", s.tail());
}

#[test]
fn jobs_pipeline_stop_fg_kill() {
    let Some(mut s) = Sh::start() else { return };
    s.send(b"cat | cat\r");
    settle();
    s.send(b"\x1a");
    s.expect("stopped  cat | cat");
    s.prompt();
    s.send(b"fg\r");
    settle();
    s.send(b"\x03");
    s.prompt();
    s.line("ps -o comm= -s $$");
    assert!(!s.tail().lines().any(|l| l.trim() == "cat"), "{}", s.tail());
    s.line("true | cat");
    s.line("echo alive");
    assert!(s.tail().contains("alive"));
}

#[test]
fn jobs_background_and_bg() {
    let Some(mut s) = Sh::start() else { return };
    s.line("sleep 1 &");
    assert!(s.tail().contains("[1] "), "{}", s.tail());
    std::thread::sleep(Duration::from_millis(1300));
    s.line("");
    s.expect("[1]+ done  sleep 1");
    s.send(b"sleep 5\r");
    settle();
    s.send(b"\x1a");
    s.expect("stopped  sleep 5");
    s.prompt();
    s.line("bg");
    s.line("jobs");
    assert!(s.tail().contains("running  sleep 5"), "{}", s.tail());
}

#[test]
fn jobs_ctrl_c_at_prompt_and_failed_spawn() {
    let Some(mut s) = Sh::start() else { return };
    s.send(b"\x03");
    s.prompt(); // the editor (T6) starts a new prompt after ^C
    s.line("echo alive");
    assert!(s.tail().contains("alive"));
    s.line("true | /nonexistent | cat");
    assert!(
        s.tail().contains("msh: command not found: /nonexistent"),
        "{}",
        s.tail()
    );
    s.line("echo next");
    assert!(s.tail().contains("next"));
}

#[test]
fn jobs_editor_stop_fg_quit() {
    let have = |p: &str| {
        std::process::Command::new("sh")
            .args(["-c", &format!("command -v {p}")])
            .output()
            .is_ok_and(|o| o.status.success())
    };
    let Some(ed) = ["vi", "less"].into_iter().find(|p| have(p)) else {
        eprintln!("skip: neither vi nor less");
        return;
    };
    let Some(mut s) = Sh::start() else { return };
    let quit = if ed == "vi" { ":q!\r" } else { "q" };
    s.send(format!("{ed} /etc/hostname\r").as_bytes());
    std::thread::sleep(Duration::from_millis(800));
    s.send(b"\x1a");
    s.expect("stopped  ");
    s.prompt();
    s.line("echo between");
    s.send(b"fg\r");
    std::thread::sleep(Duration::from_millis(800));
    s.send(quit.as_bytes());
    s.prompt();
    s.line("echo after");
    assert!(s.tail().contains("after"));
}

#[test]
fn jobs_exit_with_stopped_job() {
    let Some(mut s) = Sh::start() else { return };
    s.send(b"sleep 100\r");
    settle();
    s.send(b"\x1a");
    s.expect("stopped");
    s.prompt();
    s.line("exit");
    assert!(
        s.tail().contains("msh: there are stopped jobs"),
        "{}",
        s.tail()
    );
    s.send(b"exit\r");
    let st = s.p.wait();
    assert_eq!(st.code(), Some(1), "status of the first exit");
}

#[test]
fn jobs_ctrl_z_in_subst_does_not_hang() {
    let Some(mut s) = Sh::start() else { return };
    s.send(b"echo got$(sleep 1; echo x)\r");
    settle();
    s.send(b"\x1a");
    s.prompt();
    assert!(s.tail().contains("gotx"), "{}", s.tail());
}
