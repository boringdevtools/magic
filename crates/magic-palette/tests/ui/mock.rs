//! `magic-palette --mock` end to end, headless (`MAGIC_PALETTE_SHELL=null`): the real daemon and
//! the bundled kaihuman plugin against the fake GitHub server; fixture rows reach the plugin, a
//! write lands in the fake repository, nothing points outside the mock root. Owner: L2 mock.

use std::time::{Duration, Instant};

use magic_palette::mock::{Mock, Options, Step};
use palette_core::sock::Cmd;

const BIN: &str = env!("CARGO_BIN_EXE_magic-palette");

fn key(k: &str) -> Step {
    Step::Send(Cmd::Key(k.into()))
}

fn wait_until(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(secs), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn mock_headless_fixture_rows_write_roundtrip_and_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("mock");
    let mock = Mock::prepare(
        &root,
        &Options {
            theme: Some("midnight".into()),
            ..Options::default()
        },
    )
    .unwrap();
    let mut child = mock
        .daemon(std::path::Path::new(BIN), true)
        .env("MAGIC_PALETTE_SHELL", "null")
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(tmp.path().join("daemon.stderr")).unwrap())
        .spawn()
        .unwrap();
    assert!(mock.wait_socket(&mut child, Duration::from_secs(20)));
    let idea = ".kh/ideas/palette-sticky-notes.md";
    let before = mock.server.file(idea).expect("seeded idea");

    // `>id <slug>: <text>` typed key by key: every re-query answers with `replace:false`, and
    // only the newest answer may show, so Enter hits the "Log on …" row (stale rows would put
    // "Palette sticky notes" (open) first).
    let shot = tmp.path().join("ideas.png");
    mock.run_script(&[Step::Send(Cmd::Show)]).unwrap();
    // Plugins start after the first frame; kaihuman's `ready` reads the repo's link settings.
    wait_until("kaihuman ready", 20, || {
        mock.server
            .log()
            .iter()
            .any(|(_, p)| p.ends_with(".kh/command-palette.settings.json"))
    });
    let mut steps = vec![Step::Wait(Duration::from_millis(300)), key("text:>id")];
    for c in "palette-sticky-notes: tried the mock run".chars() {
        steps.push(if c == ' ' {
            key("space")
        } else {
            key(&format!("text:{c}"))
        });
        steps.push(Step::Wait(Duration::from_millis(40)));
    }
    mock.run_script(&steps).unwrap();
    // The ideas mode read the seeded folder through the fake (fixture rows present).
    wait_until("ideas listed", 20, || {
        mock.server
            .log()
            .iter()
            .any(|(m, p)| m == "GET" && p.ends_with(idea))
    });
    mock.run_script(&[
        Step::Wait(Duration::from_millis(1500)),
        Step::Send(Cmd::Shot(shot.display().to_string())),
        key("enter"),
    ])
    .unwrap();
    wait_until("idea log written", 20, || {
        mock.server
            .file(idea)
            .is_some_and(|t| t.contains("tried the mock run"))
    });
    assert!(mock.server.file(idea).unwrap().len() > before.len());
    assert!(std::fs::metadata(&shot).unwrap().len() > 1000, "screenshot");

    // Isolation: every request the plugin made went to the fake, with the mock token.
    let log = mock.server.log();
    assert!(!log.is_empty());
    let env = mock.env();
    assert_eq!(
        env.get("KAIHUMAN_GITHUB_API").cloned().flatten(),
        Some(mock.server.base())
    );
    assert_eq!(
        env.get("DBUS_SESSION_BUS_ADDRESS"),
        Some(&None),
        "no Secret Service"
    );
    assert_eq!(
        env.get("MAGIC_PALETTE_MOCK").cloned().flatten().as_deref(),
        Some("1")
    );

    mock.run_script(&[Step::Send(Cmd::Quit)]).unwrap();
    wait_until("daemon exit", 10, || {
        matches!(child.try_wait(), Ok(Some(_)))
    });
    let stderr = std::fs::read_to_string(tmp.path().join("daemon.stderr")).unwrap();
    assert!(!stderr.contains("keyring"), "{stderr}");
    // Nothing was written outside the root: the plugin's state lives under it.
    assert!(root.join("state").exists() && root.join("cache").exists());
    drop(mock);
    assert!(!root.exists(), "root removed on exit");
}
