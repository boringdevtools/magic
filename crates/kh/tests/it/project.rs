//! `kh project` tests. Owner: D1.

use crate::business::{B, seed_gh, seed_local};
use crate::harness::read;

#[test]
fn list_and_new_on_github() {
    let kh = seed_gh();
    let l = kh.run(&["project", "list"]).ok().lines();
    assert_eq!(l.len(), 1);
    assert_eq!(
        (
            l[0]["kind"].as_str(),
            l[0]["id"].as_str(),
            l[0]["client"].as_str()
        ),
        (
            Some("project"),
            Some("acme-gmbh/website"),
            Some("acme-gmbh")
        )
    );
    assert_eq!(l[0]["rate"], 9500);
    assert_eq!(l[0]["minutes_used"], 450);

    let r = kh
        .run(&[
            "project",
            "new",
            "acme-gmbh",
            "app",
            "--name",
            "App",
            "--rate",
            "95",
            "--per",
            "day",
        ])
        .ok()
        .json();
    assert_eq!(
        (r["action"].as_str(), r["id"].as_str()),
        (Some("project.new"), Some("acme-gmbh/app"))
    );
    let y = kh
        .gh
        .file(&format!("{B}/clients/acme-gmbh/projects/app.yaml"))
        .unwrap();
    assert!(y.contains("per: day") && y.contains("amount: 9500"), "{y}");
    assert_eq!(
        kh.run(&["project", "list", "--client", "acme-gmbh"])
            .ok()
            .lines()
            .len(),
        2
    );
    assert_eq!(
        kh.run(&["project", "list", "--client", "other"])
            .ok()
            .lines()
            .len(),
        0
    );
    // duplicate, unknown client
    assert_eq!(
        kh.run(&["project", "new", "acme-gmbh", "app", "--name", "App"])
            .code,
        6
    );
    assert_eq!(
        kh.run(&["project", "new", "nope", "app", "--name", "App"])
            .code,
        5
    );
}

#[test]
fn retainer_needs_all_its_parts_locally() {
    let (kh, dir) = seed_local();
    let r = kh.run(&[
        "project",
        "new",
        "acme-gmbh",
        "care",
        "--name",
        "Care",
        "--retainer-amount",
        "500",
    ]);
    assert_eq!(r.code, 6, "{r:?}");
    assert!(
        r.error()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("next billing date")
    );
    kh.run(&[
        "project",
        "new",
        "acme-gmbh",
        "care",
        "--name",
        "Care",
        "--retainer-amount",
        "1.200,50",
        "--retainer-every",
        "quarterly",
        "--retainer-next",
        "2026-12-01",
        "--retainer-description",
        "Care plan",
    ])
    .ok();
    let y = read(&dir.join(format!("{B}/clients/acme-gmbh/projects/care.yaml")));
    assert!(
        y.contains("amount: 120050") && y.contains("interval: quarterly"),
        "{y}"
    );
}
