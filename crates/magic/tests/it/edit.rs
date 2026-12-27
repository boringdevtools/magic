//! `ee new`, `ee edit`, `ee rm`, `ee mv` with stub editors.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use crate::common::*;

/// A stub editor script; the marker is assembled at run time so the script
/// itself never holds it.
fn editor(w: &World, name: &str, body: &str) -> PathBuf {
    let p = w.tmp.path().join(name);
    fs::write(&p, format!("#!/bin/sh\nm=EE_TEST_PLAINTEXT_\n{body}\n")).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn clean_runtime(w: &World) {
    let left: Vec<_> = fs::read_dir(w.runtime())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("magic-ee."))
        .collect();
    assert!(left.is_empty(), "temp dirs left: {left:?}");
}

fn age(w: &World, name: &str) -> Vec<u8> {
    fs::read(w.store().join(format!("{name}.age"))).unwrap()
}

#[test]
fn append_reencrypts() {
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let before = age(&w, "prod");
    let ed = editor(&w, "ed", "printf '# %sMARKER\\n' \"$m\" >> \"$1\"");
    let o = w.ee(&["edit", "prod"]).env("VISUAL", &ed).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_ne!(age(&w, "prod"), before);
    let d = w.ee(&["decrypt", "prod"]).output().unwrap();
    assert_eq!(out(&d), format!("export A=1\n# {MARKER}\n"));
    w.assert_no_marker();
    clean_runtime(&w);
}

#[test]
fn nochange_keeps_bytes() {
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let before = age(&w, "prod");
    let ed = editor(&w, "ed", "true");
    let o = w.ee(&["edit", "prod"]).env("VISUAL", &ed).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("unchanged"), "{}", err(&o));
    assert_eq!(age(&w, "prod"), before);
    clean_runtime(&w);
}

#[test]
fn failing_editor_aborts() {
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let before = age(&w, "prod");
    let ed = editor(&w, "ed", "echo x >> \"$1\"; exit 1");
    let o = w.ee(&["edit", "prod"]).env("VISUAL", &ed).output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert_eq!(age(&w, "prod"), before);
    clean_runtime(&w);
}

#[test]
fn rename_save_is_saved() {
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let ed = editor(
        &w,
        "ed",
        "cp \"$1\" \"$1.new\"; echo 'export D=4' >> \"$1.new\"; mv \"$1.new\" \"$1\"",
    );
    let o = w.ee(&["edit", "prod"]).env("VISUAL", &ed).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let d = w.ee(&["decrypt", "prod"]).output().unwrap();
    assert_eq!(out(&d), "export A=1\nexport D=4\n");
    clean_runtime(&w);
}

#[test]
fn argv_and_env_are_clean() {
    let w = World::new();
    w.seed("prod", format!("export A={MARKER}\n").as_bytes());
    let log = w.tmp.path().join("log");
    let ed = editor(
        &w,
        "ed",
        &format!("echo \"$@\" > {l}; env >> {l}", l = log.display()),
    );
    let o = w
        .ee(&["edit", "prod"])
        .env("VISUAL", &ed)
        .env("MAGIC_EE_KEY", KEY)
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let text = fs::read_to_string(&log).unwrap();
    assert!(text.contains("magic-ee."), "{text}");
    assert!(!text.contains(MARKER) && !text.contains("EEK1"), "{text}");
    assert!(!text.contains("MAGIC_EE_KEY"), "{text}");
    w.assert_no_marker();
    clean_runtime(&w);
}

#[test]
fn new_then_use() {
    let w = World::new();
    let ed = editor(&w, "ed", "echo 'export A=1' > \"$1\"");
    let o = w.ee(&["new", "prod"]).env("VISUAL", &ed).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let u = w.ee(&["prod"]).output().unwrap();
    assert_eq!(out(&u), "export A=1\n");
    clean_runtime(&w);
}

#[test]
fn new_existing_refused() {
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let ran = w.tmp.path().join("ran");
    let ed = editor(&w, "ed", &format!("touch {}", ran.display()));
    let o = w.ee(&["new", "prod"]).env("VISUAL", &ed).output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(!ran.exists());
}

#[test]
fn new_empty_is_not_created() {
    let w = World::new();
    w.seed("other", b"export A=1\n");
    let ed = editor(&w, "ed", "true");
    let o = w.ee(&["new", "prod"]).env("VISUAL", &ed).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!w.store().join("prod.age").exists());
}

#[test]
fn binary_content_round_trips() {
    let w = World::new();
    let ed = editor(&w, "ed", "printf '\\000\\377abc' > \"$1\"");
    let o = w.ee(&["new", "bin"]).env("VISUAL", &ed).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let d = w.ee(&["decrypt", "bin"]).output().unwrap();
    assert_eq!(d.stdout, b"\0\xffabc");
    clean_runtime(&w);
}

#[test]
fn edit_locked_is_refused() {
    use nix::fcntl::{Flock, FlockArg};
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let f = fs::File::create(w.store().join(".prod.lock")).unwrap();
    let _held = Flock::lock(f, FlockArg::LockExclusiveNonblock).unwrap();
    let ed = editor(&w, "ed", "true");
    let o = w.ee(&["edit", "prod"]).env("VISUAL", &ed).output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("being edited"), "{}", err(&o));
}

#[test]
fn plain_file_is_encrypted_by_edit() {
    let w = World::new();
    w.seed("other", b"export A=1\n");
    let p = w.plain("dev.env", &format!("export A={MARKER}\n"));
    let ed = editor(&w, "ed", "echo 'export B=2' >> \"$1\"");
    let o = w
        .ee(&["edit", "dev.env"])
        .env("VISUAL", &ed)
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!p.exists(), "plain original must be gone");
    let d = w.ee(&["decrypt", "dev.env"]).output().unwrap();
    assert_eq!(out(&d), format!("export A={MARKER}\nexport B=2\n"));
    w.assert_no_marker();
    clean_runtime(&w);
}

#[test]
fn rm_removes_file_keeps_lock() {
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let o = w.ee(&["rm", "prod"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!w.store().join("prod.age").exists());
    // lock files stay: unlinking one under a lock lets two lockers coexist
    assert!(w.store().join(".prod.lock").exists());
    let o = w.ee(&["rm", "prod"]).output().unwrap();
    assert_eq!(code(&o), 1);
}

#[test]
fn mv_renames_and_name_check_holds() {
    let w = World::new();
    w.seed("a", b"export A=1\n");
    let o = w.ee(&["mv", "a", "b"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!w.store().join("a.age").exists());
    let u = w.ee(&["b"]).output().unwrap();
    assert_eq!(out(&u), "export A=1\n");
    // a hand copy under another name fails the name check
    fs::copy(w.store().join("b.age"), w.store().join("c.age")).unwrap();
    let o = w.ee(&["decrypt", "c"]).output().unwrap();
    assert_eq!(code(&o), 4, "{}", err(&o));
}

fn dead(pid: i32) -> bool {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(s) => s.rsplit(") ").next().is_some_and(|r| r.starts_with('Z')),
    }
}

fn signal_session(sig: nix::sys::signal::Signal, want: i32) {
    use std::time::{Duration, Instant};
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let pidf = w.tmp.path().join("editor.pid");
    let ed = editor(
        &w,
        "ed",
        &format!(
            "printf '%sMARKER' \"$m\" >> \"$1\"; echo $$ > {p}.tmp; mv {p}.tmp {p}; exec sleep 30",
            p = pidf.display()
        ),
    );
    let mut child = w.ee(&["edit", "prod"]).env("VISUAL", &ed).spawn().unwrap();
    let t = Instant::now();
    while !pidf.exists() {
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "editor never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let editor_pid: i32 = fs::read_to_string(&pidf).unwrap().trim().parse().unwrap();
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(child.id() as i32), sig).unwrap();
    let st = child.wait().unwrap();
    assert_eq!(st.code(), Some(want));
    let t = Instant::now();
    while !dead(editor_pid) {
        assert!(t.elapsed() < Duration::from_secs(5), "editor still alive");
        std::thread::sleep(Duration::from_millis(20));
    }
    clean_runtime(&w);
    w.assert_no_marker();
}

#[test]
fn sigterm_cleans_up() {
    signal_session(nix::sys::signal::Signal::SIGTERM, 143);
}

#[test]
fn sighup_cleans_up() {
    signal_session(nix::sys::signal::Signal::SIGHUP, 129);
}

fn wait_for(p: &std::path::Path) {
    let t = std::time::Instant::now();
    while !p.exists() {
        assert!(t.elapsed() < std::time::Duration::from_secs(10), "no {p:?}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A terminal sends Ctrl-C to the whole foreground group: the editor dies of
/// INT, ee itself keeps its INT blocked, reports the editor and cleans up.
#[test]
fn sigint_to_group_aborts_cleanly() {
    use std::os::unix::process::CommandExt;
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let before = age(&w, "prod");
    let pidf = w.tmp.path().join("editor.pid");
    let ed = editor(
        &w,
        "ed",
        &format!(
            "printf '%sMARKER' \"$m\" >> \"$1\"; echo $$ > {p}.tmp; mv {p}.tmp {p}; exec sleep 30",
            p = pidf.display()
        ),
    );
    let mut cmd = w.ee(&["edit", "prod"]);
    cmd.env("VISUAL", &ed).process_group(0);
    let mut child = cmd.spawn().unwrap();
    wait_for(&pidf);
    let editor_pid: i32 = fs::read_to_string(&pidf).unwrap().trim().parse().unwrap();
    nix::sys::signal::killpg(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGINT,
    )
    .unwrap();
    let st = child.wait().unwrap();
    // The INT reaches the editor and ee together. If ee's signal thread sees it
    // while the editor still runs, the editor's death aborts the session (exit 1,
    // "stopped abnormally; nothing saved"); if the editor was already reaped,
    // the thread aborts like TERM (exit 128 + 2). Both save nothing and wipe.
    assert!(
        matches!(st.code(), Some(1) | Some(130)),
        "exit {:?} {st:?}",
        st.code()
    );
    let t = std::time::Instant::now();
    while !dead(editor_pid) {
        assert!(t.elapsed().as_secs() < 5, "editor still alive");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(age(&w, "prod"), before);
    clean_runtime(&w);
    w.assert_no_marker();
}

/// INT to ee alone (no terminal involved) is held back while the editor runs:
/// the session continues and ends normally.
#[test]
fn sigint_to_ee_alone_is_ignored_while_editing() {
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let before = age(&w, "prod");
    let started = w.tmp.path().join("started");
    let ed = editor(&w, "ed", &format!("touch {}; sleep 1", started.display()));
    let mut child = w.ee(&["edit", "prod"]).env("VISUAL", &ed).spawn().unwrap();
    wait_for(&started);
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGINT,
    )
    .unwrap();
    let st = child.wait().unwrap();
    assert_eq!(st.code(), Some(0));
    assert_eq!(age(&w, "prod"), before);
    clean_runtime(&w);
    w.assert_no_marker();
}

#[test]
fn conflict_saves_copy() {
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let ed = editor(
        &w,
        "ed",
        &format!(
            "echo 'export B=2' >> \"$1\"; echo junk > {}/prod.age",
            w.store().display()
        ),
    );
    let o = w.ee(&["edit", "prod"]).env("VISUAL", &ed).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(fs::read(w.store().join("prod.age")).unwrap(), b"junk\n");
    let copy = fs::read_dir(w.store())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| n.starts_with("prod-conflict-") && n.ends_with(".age"))
        .expect("conflict copy");
    let name = copy.trim_end_matches(".age");
    let d = w.ee(&["decrypt", name]).output().unwrap();
    assert_eq!(out(&d), "export A=1\nexport B=2\n");
    clean_runtime(&w);
}

#[test]
fn mv_plain_source_ends_encrypted() {
    let w = World::new();
    w.seed("other", b"export O=1\n");
    let p = w.plain("a", &format!("export A={MARKER}\n"));
    let o = w.ee(&["mv", "a", "b"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!p.exists());
    let d = w.ee(&["decrypt", "b"]).output().unwrap();
    assert_eq!(out(&d), format!("export A={MARKER}\n"));
    w.assert_no_marker();
}

#[test]
fn mv_refuses_existing_target() {
    let w = World::new();
    w.seed("a", b"export A=1\n");
    w.seed("b", b"export B=1\n");
    let o = w.ee(&["mv", "a", "b"]).output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(w.store().join("a.age").exists());
}
