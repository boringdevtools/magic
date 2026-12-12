//! `kh client` tests. Owner: D1.

use crate::business::{B, CLIENT_PATH, seed_gh, seed_local};
use crate::harness::read;

const NEW: [&str; 10] = [
    "--name",
    "Beta GmbH",
    "--street",
    "Weg 1",
    "--postcode",
    "10115",
    "--city",
    "Berlin",
    "--email=max@beta.de",
    "--contact=Max",
];

fn new_args<'a>(slug: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    let mut a = vec!["client", "new", slug];
    a.extend(NEW);
    a.extend(extra);
    a
}

#[test]
fn list_show_and_new_on_github() {
    let kh = seed_gh();
    let l = kh.run(&["client", "list"]).ok().lines();
    assert_eq!(l.len(), 1);
    assert_eq!(
        (
            l[0]["kind"].as_str(),
            l[0]["id"].as_str(),
            l[0]["stage"].as_str()
        ),
        (Some("client"), Some("acme-gmbh"), Some("active"))
    );
    assert_eq!(l[0]["path"], CLIENT_PATH);
    assert_eq!(l[0]["billed_this_year"], 84788);
    assert_eq!(l[0]["unbilled_minutes"], 0);
    assert_eq!(
        kh.run(&["client", "list", "--stage", "lead"])
            .ok()
            .lines()
            .len(),
        0
    );

    let s = kh.run(&["client", "show", "acme-gmbh"]).ok().json();
    assert_eq!(s["client"]["name"], "Acme GmbH");
    assert_eq!(s["invoices"][0]["number"], "RE-2026-0001");
    assert_eq!(s["invoices"][0]["state"], "paid");
    assert_eq!(s["offers"][0]["number"], "AN-2026-001");
    assert_eq!(s["projects"][0]["minutes_used"], 450);
    assert!(s["timeline"].as_array().unwrap().len() >= 3);
    assert_eq!(kh.run(&["client", "show", "nope"]).code, 5);

    let r = kh.run(&new_args("beta", &[])).ok().json();
    assert_eq!(
        (r["action"].as_str(), r["id"].as_str()),
        (Some("client.new"), Some("beta"))
    );
    let y = kh
        .gh
        .file(&format!("{B}/clients/beta/client.yaml"))
        .unwrap();
    assert!(
        y.contains("name: Beta GmbH") && y.contains("stage: lead"),
        "{y}"
    );
    assert!(y.contains("max@beta.de"), "{y}");
    // a second one with the same slug, and a bad one, are exit 6
    assert_eq!(kh.run(&new_args("beta", &[])).code, 6);
    let bad = kh.run(&["client", "new", "gamma", "--name", "G", "--street", "x"]);
    assert_eq!(bad.code, 6, "{bad:?}");
    assert!(
        kh.gh
            .file(&format!("{B}/clients/gamma/client.yaml"))
            .is_none()
    );
    assert_eq!(kh.run(&["client", "list"]).ok().lines().len(), 2);
}

#[test]
fn stage_keeps_the_comments_of_a_hand_edited_file() {
    let (kh, dir) = seed_local();
    let f = dir.join(CLIENT_PATH);
    let text = read(&f).replace("stage: active", "stage: active # keep me");
    std::fs::write(&f, format!("# Our biggest client\n{text}")).unwrap();

    let r = kh
        .run(&["client", "stage", "acme-gmbh", "past"])
        .ok()
        .json();
    assert_eq!(r["action"], "client.stage");
    let y = read(&f);
    assert!(y.starts_with("# Our biggest client\n"), "{y}");
    assert!(y.contains("stage: past # keep me"), "{y}");

    // same stage again, unknown stage, unknown client
    assert_eq!(kh.run(&["client", "stage", "acme-gmbh", "past"]).code, 6);
    assert_eq!(kh.run(&["client", "stage", "acme-gmbh", "bogus"]).code, 6);
    assert_eq!(kh.run(&["client", "stage", "nope", "past"]).code, 5);
}

#[test]
fn todo_and_log_create_and_extend_the_client_files() {
    let (kh, dir) = seed_local();
    kh.run(&["client", "todo", "acme-gmbh", "send", "the", "draft"])
        .ok();
    let todos = dir.join(format!("{B}/clients/acme-gmbh/todos.todos.md"));
    assert!(read(&todos).contains("send the draft"));
    kh.run(&["client", "todo", "acme-gmbh", "call back"]).ok();
    let t = read(&todos);
    assert!(
        t.contains("send the draft") && t.contains("call back"),
        "{t}"
    );

    let r = kh
        .run(&["client", "log", "acme-gmbh", "called Max"])
        .ok()
        .json();
    assert_eq!(r["action"], "client.log");
    let log = read(&dir.join(format!("{B}/clients/acme-gmbh/log.actionlog.md")));
    assert!(log.contains("called Max"), "{log}");
    assert_eq!(kh.run(&["client", "log", "nope", "x"]).code, 5);
    assert_eq!(kh.run(&["client", "log", "acme-gmbh", "   "]).code, 6);
}

#[test]
fn message_override_and_dry_run() {
    let kh = seed_gh();
    let before = kh.gh.head();
    let r = kh
        .run(&["--dry-run", "client", "stage", "acme-gmbh", "past"])
        .ok();
    assert!(r.stdout.contains("client.stage"), "{r:?}");
    assert_eq!(kh.gh.head(), before);
    kh.run(&[
        "--message",
        "custom: stage",
        "client",
        "stage",
        "acme-gmbh",
        "past",
    ])
    .ok();
    assert_ne!(kh.gh.head(), before);
}
