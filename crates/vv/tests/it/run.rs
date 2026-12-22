use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use std::time::{Duration, Instant};
use vv::app::{App, Focus};

fn code(a: &mut App, c: KeyCode) {
    a.key(KeyEvent::new(c, KeyModifiers::NONE));
}

fn typ(a: &mut App, s: &str) {
    for c in s.chars() {
        code(a, KeyCode::Char(c));
    }
}

fn screen(a: &mut App) -> String {
    let mut t = Terminal::new(TestBackend::new(100, 24)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let b = t.backend().buffer().clone();
    (0..24)
        .map(|y| {
            (0..100)
                .map(|x| b[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn wait(a: &mut App, wants: &[&str]) -> String {
    let t = Instant::now();
    loop {
        a.tick();
        let s = screen(a);
        if wants.iter().all(|w| s.contains(w)) {
            return s;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "{wants:?}\n{s}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The job ended and its output line is in the pane (the status may show first).
fn wait_line(a: &mut App, line: &str) {
    let t = Instant::now();
    loop {
        let s = wait(a, &["exit status: 0"]);
        if s.lines().any(|l| l.trim() == line) {
            return;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "{line}\n{s}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn dir(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (name, data) in files {
        let p = d.path().join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }
    d
}

/// A file buffer is needed for `:`.
fn app(d: &tempfile::TempDir) -> App {
    App::new(&d.path().join("a.txt")).unwrap()
}

fn bang(a: &mut App, cmd: &str) {
    typ(a, ":!");
    typ(a, cmd);
    code(a, KeyCode::Enter);
}

#[test]
fn picker_lists_tasks_and_runs_nothing_until_enter() {
    let d = dir(&[
        ("package.json", r#"{"scripts":{"build":"touch ran"}}"#),
        ("pnpm-lock.yaml", ""),
        ("Cargo.toml", "[package]\n"),
        (
            "Makefile",
            "X := $(shell touch ran)\nhello: dep\n\ttouch made\ndep:\n",
        ),
        ("justfile", "v := \"1\"\ngreet name=\"x:y\":\n  touch ran\n"),
    ]);
    let mut a = App::new(d.path()).unwrap();
    typ(&mut a, " r");
    let s = screen(&mut a);
    for want in [
        "pnpm run build",
        "cargo test",
        "cargo clippy",
        "make hello",
        "make dep",
        "just greet",
    ] {
        assert!(s.contains(want), "{want}\n{s}");
    }
    assert!(!s.contains("make X"), "{s}");
    assert!(!s.contains("just v"), "{s}");
    code(&mut a, KeyCode::Esc);
    assert!(!d.path().join("ran").exists());
    assert!(!d.path().join("made").exists());
}

#[test]
fn typed_command_from_the_picker_runs_in_the_root() {
    let d = dir(&[("a.txt", "x\n")]);
    let mut a = App::new(d.path()).unwrap();
    typ(
        &mut a,
        " recho out-$((1+1)); echo e-$((2+2)) >&2; touch here; exit 3",
    );
    code(&mut a, KeyCode::Enter);
    wait(&mut a, &["out-2", "e-4", "exit status: 3"]);
    assert!(d.path().join("here").exists());
}

#[test]
fn bang_command_streams_strips_escapes_and_reports_status() {
    let script = r"printf '\033[31mred\033[0m\n50%%\r99%%\n'; cat";
    let d = dir(&[("a.txt", "x\n"), ("s.sh", script)]);
    let mut a = app(&d);
    bang(&mut a, "sh s.sh");
    // `cat` returns at once: stdin is null.
    let s = wait(&mut a, &["red", "99%", "exit status: 0"]);
    assert!(!s.contains("[31m") && !s.contains("50%\n"), "{s}");
    assert!(s.contains("OUTPUT"), "{s}");
    code(&mut a, KeyCode::Char('q'));
    assert!(!screen(&mut a).contains("exit status"));
    assert!(!a.quit);
}

#[test]
fn endless_output_stays_responsive_and_ctrl_c_kills() {
    let d = dir(&[("a.txt", "x\n")]);
    let mut a = app(&d);
    bang(&mut a, "tr '\\0' z </dev/zero");
    wait(&mut a, &["zzzz"]);
    for _ in 0..50 {
        let t = Instant::now();
        a.tick();
        assert!(t.elapsed() < Duration::from_millis(500));
    }
    a.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    wait(&mut a, &["signal"]);
}

/// The command leaves a grandchild behind that would create `marker` after a while.
const SPAWNER: &str = "(sleep 0.5; touch marker) & echo go-$((1+1)); sleep 30";

#[test]
fn close_replace_and_quit_kill_the_process_group() {
    for how in ["close", "replace", "quit"] {
        let d = dir(&[("a.txt", "x\n")]);
        let mut a = app(&d);
        bang(&mut a, SPAWNER);
        wait(&mut a, &["go-2", "running"]);
        match how {
            "close" => code(&mut a, KeyCode::Esc),
            "replace" => {
                typ(&mut a, " recho second");
                code(&mut a, KeyCode::Enter);
                wait(&mut a, &["second", "exit status: 0"]);
            }
            _ => drop(a),
        }
        std::thread::sleep(Duration::from_millis(900));
        assert!(!d.path().join("marker").exists(), "{how}");
    }
}

#[test]
fn enter_on_a_location_opens_it_and_records_the_jump() {
    let d = dir(&[("a.txt", "x\n"), ("src/b.rs", "one\ntwo\nthree\n")]);
    let mut a = app(&d);
    bang(&mut a, "echo '  --> src/b.rs:3:2'");
    wait_line(&mut a, "--> src/b.rs:3:2");
    typ(&mut a, "gg");
    code(&mut a, KeyCode::Enter);
    let b = a.current().unwrap();
    assert!(b.path.ends_with("src/b.rs"), "{}", screen(&mut a));
    assert_eq!(a.current().unwrap().editor.cursor_chars(), (2, 1));
    assert_eq!(a.focus, Focus::Editor);
    // The pane stays; the editor has the keys again.
    let s = screen(&mut a);
    assert!(s.contains("exit status") && s.contains("NORMAL"), "{s}");
    a.key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
    assert!(a.current().unwrap().path.ends_with("a.txt"));
}

#[test]
fn tab_cycles_through_the_pane_and_scrolling_works() {
    let d = dir(&[("a.txt", "x\n")]);
    let mut a = app(&d);
    bang(&mut a, "seq 1 200");
    wait(&mut a, &["200", "exit status: 0"]);
    typ(&mut a, "gg");
    let s = screen(&mut a);
    assert!(s.lines().any(|l| l.trim() == "1"), "{s}");
    code(&mut a, KeyCode::PageDown);
    typ(&mut a, "j");
    typ(&mut a, "G");
    assert!(screen(&mut a).lines().any(|l| l.trim() == "200"));
    code(&mut a, KeyCode::Tab);
    assert_eq!(a.focus, Focus::Tree);
    code(&mut a, KeyCode::Tab);
    assert_eq!(a.focus, Focus::Editor);
    assert!(screen(&mut a).contains("NORMAL"));
    code(&mut a, KeyCode::Tab);
    assert!(screen(&mut a).contains("OUTPUT"));
}

#[test]
fn enter_runs_the_typed_command_unless_it_names_a_task() {
    let files = [("a.txt", "x\n"), ("Makefile", "lints:\n\ttouch task\n")];
    // `ls` only matches the task fuzzily.
    let d = dir(&files);
    let mut a = App::new(d.path()).unwrap();
    typ(&mut a, " rls");
    code(&mut a, KeyCode::Enter);
    wait(&mut a, &["$ ls ", "exit status: 0"]);
    assert!(!d.path().join("task").exists());
    for query in ["", "lin", "make li"] {
        let d = dir(&files);
        let mut a = App::new(d.path()).unwrap();
        typ(&mut a, " r");
        typ(&mut a, query);
        code(&mut a, KeyCode::Enter);
        wait(&mut a, &["$ make lints", "exit status"]);
    }
}

#[test]
fn no_key_edits_the_buffer_while_the_pane_has_the_focus() {
    use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    for key in ['h', 'n', 'p'] {
        let d = dir(&[("a.txt", "alpha al\n")]);
        let mut a = app(&d);
        bang(&mut a, "seq 1 3");
        wait(&mut a, &["exit status: 0"]);
        a.key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
        typ(&mut a, "A");
        let s = screen(&mut a);
        let row = s.lines().position(|l| l.contains("exit status")).unwrap();
        a.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row: row as u16 + 1,
            modifiers: KeyModifiers::NONE,
        });
        a.key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::CONTROL));
        assert_eq!(a.current().unwrap().editor.text(), "alpha al\n", "{key}");
    }
}

#[test]
fn locations_through_dotdot_and_links_keep_the_line() {
    let d = dir(&[("sub/a.txt", "x\n"), ("x.ts", "one\ntwo\nthree\n")]);
    #[cfg(unix)]
    std::os::unix::fs::symlink(d.path().join("x.ts"), d.path().join("sub/l.ts")).unwrap();
    for loc in ["../x.ts:3:2", "l.ts:3:2"] {
        let mut a = App::new(&d.path().join("sub/a.txt")).unwrap();
        bang(&mut a, &format!("echo {loc}"));
        wait_line(&mut a, loc);
        typ(&mut a, "gg");
        code(&mut a, KeyCode::Enter);
        let b = a.current().unwrap();
        assert!(b.path.ends_with("x.ts"), "{loc}");
        assert_eq!(b.editor.cursor_chars(), (2, 1), "{loc}");
    }
}
