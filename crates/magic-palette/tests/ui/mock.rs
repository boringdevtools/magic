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

/// Plan palette-7 section 11: `magic palette demo` shows every new mode with data. Each mode is
/// asked through `query --json --mode <id>` with the mock's environment (fake bins first on
/// PATH, fake rates/Claude server, seeded `.desktop` files, files and clipboard history).
#[test]
fn mock_demo_has_rows_for_every_new_mode() {
    let tmp = tempfile::tempdir().unwrap();
    let mock = Mock::prepare(&tmp.path().join("mock"), &Options::default()).unwrap();
    let query = |mode: &str, text: &str| {
        let mut c = std::process::Command::new(BIN);
        c.args(["query", "--json", "--mode", mode, "--", text]);
        for (k, v) in mock.env() {
            match v {
                Some(v) => c.env(k, v),
                None => c.env_remove(k),
            };
        }
        let o = c.output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    };
    let cases: &[(&str, &str, &str)] = &[
        ("apps", "editor", "Text Editor"),
        ("windows", "", "Release notes"),
        ("workspaces", "", "2 windows: ~/src/magic"),
        ("plugins", "", "kaihuman"),
        ("system", "", "Power off"),
        ("clipboard", "", "magic.boringdevtools.com"),
        ("clipboard", "image", "Image 640×360 · PNG"),
        ("symbols", "grinning", "😀"),
        ("convert", "2+3*4", "14"),
        ("convert", "10 usd in eur", "EUR"),
        ("network", "", "Work VPN"),
        ("files", "meeting", "meeting-notes.md"),
        ("web", "rs serde", "Search docs.rs"),
        ("usage", "", "%"),
        ("find", "release", "release checklist for the demo"),
        ("find", "budget", "budget-2027.txt"),
        ("repos", "magic", "boringdevtools/magic"),
        ("env", "", "legacy"),
        ("power", "", "Performance"),
        ("power", "perf", "Fastest, more power and heat"),
        ("transcribe", "", "Start dictation"),
        ("web_search", "", "Does the BFSG apply"),
        ("web_search", "new question", "Search: new question"),
        ("github", "", "Approve all 1 PR ready"),
        ("github", "dark", "Add dark mode toggle"),
        ("claude_code", "", "Demo skill in notes"),
        (
            "claude_code",
            "demo fix the login bug",
            "/my-demo-skill fix the login bug",
        ),
    ];
    let mut failed = Vec::new();
    for (mode, text, want) in cases {
        // currency fetches on the first ask; the second one reads the cache
        let mut out = query(mode, text);
        if !out.contains(want) {
            std::thread::sleep(Duration::from_millis(500));
            out = query(mode, text);
        }
        if !out.contains(want) {
            failed.push(format!("{mode} {text:?}: want {want:?} in\n{out}"));
        }
    }
    let hidden = query("apps", "hidden");
    assert!(!hidden.contains("Hidden Helper"), "{hidden}");
    assert!(failed.is_empty(), "{}", failed.join("\n---\n"));
}

/// Parity lane: launching an app records it in `usage.json`, and the next empty root shows that
/// app first (frecency, then name). Rows read from the `MAGIC_PALETTE_TRACE` lines.
#[test]
fn mock_launched_app_leads_the_empty_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("mock");
    let mock = Mock::prepare(&root, &Options::default()).unwrap();
    let err = tmp.path().join("daemon.stderr");
    let mut child = mock
        .daemon(std::path::Path::new(BIN), false)
        .env("MAGIC_PALETTE_SHELL", "null")
        .env("MAGIC_PALETTE_TRACE", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&err).unwrap())
        .spawn()
        .unwrap();
    assert!(mock.wait_socket(&mut child, Duration::from_secs(20)));
    let traced = |want: &str| {
        std::fs::read_to_string(&err)
            .unwrap_or_default()
            .lines()
            .any(|l| l.contains(want))
    };
    mock.run_script(&[Step::Send(Cmd::Show)]).unwrap();
    // Alphabetical before any launch.
    wait_until("apps listed", 20, || {
        traced(r#"input="" rows=8 first="System Monitor""#)
    });
    mock.run_script(&[key("text:web brow")]).unwrap();
    wait_until("browser row", 20, || {
        std::fs::read_to_string(&err)
            .unwrap_or_default()
            .lines()
            .any(|l| l.contains(r#"input="web brow""#) && l.contains(r#"first="Web Browser""#))
    });
    mock.run_script(&[key("enter")]).unwrap();
    let usage = root.join("state/magic/palette/usage.json");
    wait_until("launch recorded", 10, || {
        std::fs::read_to_string(&usage)
            .is_ok_and(|t| t.contains("apps\\u001forg.mock.Browser.desktop"))
    });
    mock.run_script(&[Step::Send(Cmd::Show)]).unwrap();
    wait_until("browser leads the empty root", 20, || {
        traced(r#"input="" rows=8 first="Web Browser""#)
    });
    mock.run_script(&[Step::Send(Cmd::Quit)]).unwrap();
    wait_until("daemon exit", 10, || {
        matches!(child.try_wait(), Ok(Some(_)))
    });
}

/// Parity G8: a `[[tool]]` added to `palette.toml` works after `reload` (no daemon restart).
#[test]
fn mock_reload_applies_new_link_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("mock");
    let mock = Mock::prepare(&root, &Options::default()).unwrap();
    let err = tmp.path().join("daemon.stderr");
    let mut child = mock
        .daemon(std::path::Path::new(BIN), false)
        .env("MAGIC_PALETTE_SHELL", "null")
        .env("MAGIC_PALETTE_TRACE", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(&err).unwrap())
        .spawn()
        .unwrap();
    assert!(mock.wait_socket(&mut child, Duration::from_secs(20)));
    let file = mock.settings_file();
    let mut text = std::fs::read_to_string(&file).unwrap_or_default();
    text.push_str(
        "\n[[tool]]\nname = \"Logs\"\nprefix = \"zl\"\nurl = \"https://logs.example/?q={query}\"\n",
    );
    std::fs::write(&file, text).unwrap();
    mock.run_script(&[
        Step::Send(Cmd::Reload),
        Step::Send(Cmd::Show),
        key("text:>zl boom"),
    ])
    .unwrap();
    wait_until("the new tool answers", 20, || {
        std::fs::read_to_string(&err)
            .unwrap_or_default()
            .lines()
            .any(|l| l.contains(r#"first="Logs “boom”""#))
    });
    mock.run_script(&[Step::Send(Cmd::Quit)]).unwrap();
    wait_until("daemon exit", 10, || {
        matches!(child.try_wait(), Ok(Some(_)))
    });
}
