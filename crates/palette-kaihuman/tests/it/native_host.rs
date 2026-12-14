//! Native messaging host: framing, `SYNC_REPO`, manifest install and migration.

use palette_core::proto::{PluginMsg, Stream};
use palette_kaihuman::config::{Env, Settings};
use palette_kaihuman::native_host;
use serde_json::{Value, json};

use crate::harness::{Kit, Plugin};

fn frame(v: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(v).unwrap();
    let mut out = (body.len() as u32).to_ne_bytes().to_vec();
    out.extend(body);
    out
}

fn answers(mut out: &[u8]) -> Vec<Value> {
    let mut v = vec![];
    while out.len() >= 4 {
        let n = u32::from_ne_bytes(out[..4].try_into().unwrap()) as usize;
        v.push(serde_json::from_slice(&out[4..4 + n]).unwrap());
        out = &out[4 + n..];
    }
    v
}

fn sync(env: &Env, repo: &str, at: u64) -> Value {
    let input = frame(&json!({"type": "SYNC_REPO", "repo": repo, "changedAt": at}));
    let mut out = Vec::new();
    native_host::serve(&mut input.as_slice(), &mut out, env).unwrap();
    answers(&out).remove(0)
}

#[test]
fn sync_repo_newest_wins_and_persists() {
    let kit = Kit::new(); // o/r chosen at 1
    let a = sync(&kit.env, "o/browser", 50);
    assert_eq!(a, json!({"repo": "o/browser", "changedAt": 50}));
    let s = Settings::load(&kit.env);
    assert_eq!(s.repo().as_deref(), Some("o/browser"));
    assert_eq!(s.repo_changed_at, Some(50));
    assert!(s.known_repos().contains(&"o/r".to_string()));

    // Older choice from the extension loses and the answer is ours.
    let a = sync(&kit.env, "o/old", 10);
    assert_eq!(a, json!({"repo": "o/browser", "changedAt": 50}));
    assert_eq!(
        Settings::load(&kit.env).repo().as_deref(),
        Some("o/browser")
    );
    // A name that is no repository is ignored.
    let a = sync(&kit.env, "../x", 999);
    assert_eq!(a["repo"], "o/browser");
}

#[test]
fn several_frames_and_malformed_ones() {
    let kit = Kit::new();
    let mut input = frame(&json!({"type": "SYNC_REPO", "repo": "o/r"}));
    input.extend(frame(&json!({"type": "NOPE"})));
    let mut out = Vec::new();
    native_host::serve(&mut input.as_slice(), &mut out, &kit.env).unwrap();
    let a = answers(&out);
    assert_eq!(a.len(), 2);
    assert_eq!(a[0]["repo"], "o/r");
    assert!(a[1]["error"].as_str().unwrap().starts_with("Malformed"));
}

#[test]
fn install_through_the_cli_writes_manifests_for_found_browsers() {
    let kit = Kit::new();
    std::fs::create_dir_all(kit.env.config_home.join("chromium")).unwrap();
    std::fs::create_dir_all(kit.env.config_home.join("BraveSoftware/Brave-Browser")).unwrap();
    let p = Plugin::start(kit.setup());
    p.hello(&[]);
    let id = "abcdefghijklmnopabcdefghijklmnop";
    let msgs = p.ask(
        json!({"type": "cli", "id": 1, "argv": ["native-host", "install", id],
        "tty": false, "cwd": "/"}),
    );
    assert!(
        matches!(msgs.last(), Some(PluginMsg::Done { code: None, .. })),
        "{msgs:?}"
    );
    let outs = msgs
        .iter()
        .filter(|m| {
            matches!(
                m,
                PluginMsg::CliOut {
                    stream: Stream::Out,
                    ..
                }
            )
        })
        .count();
    assert_eq!(outs, 3);
    for b in ["chromium", "BraveSoftware/Brave-Browser"] {
        let f = kit
            .env
            .config_home
            .join(b)
            .join("NativeMessagingHosts/com.kaihuman.palette.json");
        let m: Value = serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap();
        assert_eq!(m["name"], "com.kaihuman.palette");
        assert_eq!(m["type"], "stdio");
        assert_eq!(
            m["allowed_origins"],
            json!([format!("chrome-extension://{id}/")])
        );
        assert!(std::path::Path::new(m["path"].as_str().unwrap()).is_absolute());
    }
    let msgs = p.ask(
        json!({"type": "cli", "id": 2, "argv": ["native-host", "install", "bad"],
        "tty": false, "cwd": "/"}),
    );
    assert!(
        matches!(msgs.last(), Some(PluginMsg::Error { .. })),
        "{msgs:?}"
    );
    p.shutdown();
}

#[test]
fn a_cli_run_moves_old_lifosy_manifests() {
    let kit = Kit::new();
    let hosts = kit.env.config_home.join("vivaldi/NativeMessagingHosts");
    std::fs::create_dir_all(&hosts).unwrap();
    let origins = json!(["chrome-extension://abcdefghijklmnopabcdefghijklmnop/"]);
    let old = hosts.join("com.lifosy.palette.json");
    std::fs::write(&old, json!({"allowed_origins": origins}).to_string()).unwrap();
    let p = Plugin::start(kit.setup());
    p.hello(&[]);
    p.ask(json!({"type": "cli", "id": 1, "argv": ["logout"], "tty": false, "cwd": "/"}));
    assert!(!old.exists());
    let m: Value = serde_json::from_str(
        &std::fs::read_to_string(hosts.join("com.kaihuman.palette.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(m["allowed_origins"], origins);
    p.shutdown();
}
