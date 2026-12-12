//! Console login, `login --paste`, `logout` and the usage errors, through the real loop.

use std::io::{Read, Write};
use std::net::TcpStream;

use palette_core::proto::{Effect, PluginMsg, Stream};
use palette_kaihuman::auth::token;
use palette_kaihuman::config::Settings;
use serde_json::json;

use crate::fake_github::query_param;
use crate::harness::{Kit, Plugin, REPO, TOKEN};

/// A kit whose environment has no token of its own: login has to provide it.
fn bare() -> (Kit, Plugin) {
    let mut kit = Kit::new();
    kit.env.token = None;
    let p = Plugin::start(kit.setup());
    p.hello(&[]);
    (kit, p)
}

fn cli(id: u64, argv: &[&str], tty: bool) -> serde_json::Value {
    json!({"type": "cli", "id": id, "argv": argv, "tty": tty, "cwd": "/"})
}

fn post(port: u16, body: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        s,
        "POST /callback HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

fn stored(kit: &Kit) -> Option<String> {
    token::stored_secret(kit.secrets.as_ref(), token::USER).unwrap()
}

/// Reads until the `open_url` effect; returns (port, state, url).
fn wait_open_url(p: &Plugin) -> (u16, String, String) {
    loop {
        if let PluginMsg::Effect {
            effect: Effect::OpenUrl { url },
            ..
        } = p.next()
        {
            let q = url.split_once('?').unwrap().1;
            let port = query_param(q, "port").unwrap().parse().unwrap();
            return (port, query_param(q, "state").unwrap(), url);
        }
    }
}

#[test]
fn console_login_stores_token_and_repo() {
    let (kit, p) = bare();
    p.send(cli(1, &["login", "--repo", REPO], false));
    let (port, state, url) = wait_open_url(&p);
    assert!(url.starts_with("https://app.kaihuman.com/auth/cli?port="));
    let forged = post(port, "token=evil&state=nope");
    assert!(forged.starts_with("HTTP/1.1 400"));
    assert_eq!(stored(&kit), None);
    let ok = post(port, &format!("token={TOKEN}&state={state}&repo=other%2Fx"));
    assert!(ok.starts_with("HTTP/1.1 200"));

    let msgs = p.until_terminal(1);
    assert!(
        matches!(msgs.last(), Some(PluginMsg::Done { code: None, .. })),
        "{msgs:?}"
    );
    let printed = msgs.iter().any(|m| matches!(m, PluginMsg::CliOut { stream: Stream::Out, text, .. } if text.contains("Logged in") && text.contains(REPO)));
    assert!(printed, "{msgs:?}");
    assert!(msgs.iter().any(
        |m| matches!(m, PluginMsg::CliOut { stream: Stream::Err, text, .. } if text.contains(&url))
    ));
    assert_eq!(stored(&kit).as_deref(), Some(TOKEN));
    assert_eq!(Settings::load(&kit.env).repo().as_deref(), Some(REPO));
    p.shutdown();
}

#[test]
fn a_token_that_cannot_read_the_repo_is_not_stored() {
    let (kit, p) = bare();
    p.send(cli(1, &["login"], false));
    let (port, state, _) = wait_open_url(&p);
    post(port, &format!("token=wrong&state={state}"));
    let msgs = p.until_terminal(1);
    assert!(
        matches!(msgs.last(), Some(PluginMsg::Error { .. })),
        "{msgs:?}"
    );
    assert_eq!(stored(&kit), None);
    p.shutdown();
}

#[test]
fn paste_needs_a_terminal() {
    let (kit, p) = bare();
    let msgs = p.ask(cli(1, &["login", "--paste"], false));
    assert!(
        matches!(msgs.last(), Some(PluginMsg::Error { .. })),
        "{msgs:?}"
    );
    assert_eq!(stored(&kit), None);
    p.shutdown();
}

#[test]
fn paste_prompts_then_stores_on_the_answer() {
    let (kit, p) = bare();
    let msgs = p.ask(cli(1, &["login", "--paste"], true));
    let Some(PluginMsg::Prompt {
        action,
        steps,
        item,
        ..
    }) = msgs.last()
    else {
        panic!("{msgs:?}")
    };
    assert_eq!(action, "cli-login-paste");
    assert_eq!(item, &None);
    // A repo is already chosen: only the token is asked for, masked.
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].name, "token");
    assert_eq!(steps[0].kind, palette_core::proto::StepKind::Masked);

    let msgs = p.ask(
        json!({"type": "action", "id": 2, "action": "cli-login-paste",
        "inputs": {"token": format!("  {TOKEN}\n")}}),
    );
    assert!(
        matches!(msgs.last(), Some(PluginMsg::Done { toast: Some(t), .. }) if t.contains(REPO)),
        "{msgs:?}"
    );
    assert_eq!(stored(&kit).as_deref(), Some(TOKEN));
    p.shutdown();
}

#[test]
fn paste_asks_for_the_repo_when_none_is_set_and_carries_a_given_one() {
    let (kit, p) = bare();
    std::fs::remove_file(kit.env.settings_file()).unwrap();
    let msgs = p.ask(cli(1, &["login", "--paste"], true));
    let Some(PluginMsg::Prompt { steps, .. }) = msgs.last() else {
        panic!("{msgs:?}")
    };
    assert_eq!(
        steps.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["token", "repo"]
    );
    let msgs = p.ask(
        json!({"type": "action", "id": 2, "action": "cli-login-paste",
        "inputs": {"token": TOKEN, "repo": REPO}}),
    );
    assert!(
        matches!(msgs.last(), Some(PluginMsg::Done { .. })),
        "{msgs:?}"
    );
    assert_eq!(Settings::load(&kit.env).repo().as_deref(), Some(REPO));

    let msgs = p.ask(cli(3, &["login", "--paste", "--repo", REPO], true));
    let Some(PluginMsg::Prompt { steps, item, .. }) = msgs.last() else {
        panic!("{msgs:?}")
    };
    assert_eq!(steps.len(), 1);
    assert_eq!(item.as_deref(), Some(REPO));
    p.shutdown();
}

#[test]
fn paste_answers_are_validated() {
    let (kit, p) = bare();
    for inputs in [json!({}), json!({"token": "  "}), json!({"token": "wrong"})] {
        let msgs = p.ask(
            json!({"type": "action", "id": 9, "action": "cli-login-paste",
            "inputs": inputs}),
        );
        assert!(
            matches!(msgs.last(), Some(PluginMsg::Error { .. })),
            "{msgs:?}"
        );
    }
    let msgs = p.ask(json!({"type": "action", "id": 9, "action": "cli-nope"}));
    assert!(
        matches!(msgs.last(), Some(PluginMsg::Error { .. })),
        "{msgs:?}"
    );
    assert_eq!(stored(&kit), None);
    p.shutdown();
}

#[test]
fn logout_forgets_the_token() {
    let (kit, p) = bare();
    token::store_token(kit.secrets.as_ref(), TOKEN).unwrap();
    let msgs = p.ask(cli(1, &["logout"], false));
    assert!(
        matches!(msgs.last(), Some(PluginMsg::Done { code: None, .. })),
        "{msgs:?}"
    );
    assert_eq!(stored(&kit), None);
    p.shutdown();
}

#[test]
fn usage_errors_exit_2() {
    let (_kit, p) = bare();
    for argv in [
        &["nope"][..],
        &["login", "--repo"],
        &["login", "--repo", "../x"],
        &[],
    ] {
        let msgs = p.ask(cli(1, argv, false));
        assert!(
            matches!(msgs.last(), Some(PluginMsg::Done { code: Some(2), .. })),
            "{argv:?}: {msgs:?}"
        );
        assert!(msgs.iter().any(|m| matches!(
            m,
            PluginMsg::CliOut {
                stream: Stream::Err,
                ..
            }
        )));
    }
    p.shutdown();
}

#[test]
fn console_login_for_the_palette_action() {
    let (kit, _p) = bare();
    let (cx, buf) = kit.cx();
    let h = std::thread::spawn(move || palette_kaihuman::auth::login::console_login(&cx));
    // The effect carries the URL; poll the buffer for it.
    let url = loop {
        let found = crate::harness::messages(&buf)
            .into_iter()
            .find_map(|m| match m {
                PluginMsg::Effect {
                    effect: Effect::OpenUrl { url },
                    ..
                } => Some(url),
                _ => None,
            });
        if let Some(u) = found {
            break u;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let q = url.split_once('?').unwrap().1;
    let port = query_param(q, "port").unwrap().parse().unwrap();
    let state = query_param(q, "state").unwrap();
    post(
        port,
        &format!(
            "token={TOKEN}&state={state}&repo={}",
            REPO.replace('/', "%2F")
        ),
    );
    let msg = h.join().unwrap().unwrap();
    assert!(msg.contains(REPO));
    assert_eq!(stored(&kit).as_deref(), Some(TOKEN));
}
