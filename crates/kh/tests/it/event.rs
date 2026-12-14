//! `kh event` tests. Owner: B1.

use crate::harness::{Kh, read};

const FILE: &str = "name;type;start iso date;end iso date\nOffsite;general;2026-09-25;2026-09-26\nOver;general;2026-09-01;2026-09-02\nAnna;birthday;1990-09-24;1990-09-24\n";

fn kh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", "2026-09-23T10:30:00Z");
    kh
}

#[test]
fn lists_and_upcoming_on_github() {
    let kh = kh();
    kh.gh.put_file("team.events.csv", FILE);
    let all = kh.run(&["event", "list"]).ok().lines();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0]["kind"], "event");
    assert_eq!(all[0]["id"], "Offsite@2026-09-25");

    let up = kh.run(&["event", "list", "--upcoming", "5"]).ok().lines();
    let names: Vec<_> = up.iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Anna", "Offsite"]);
    assert_eq!(up[0]["label"], "TOMORROW");
    assert_eq!(up[1]["days_until"], 2);

    let one = kh
        .run(&["event", "list", "team.events.csv", "--upcoming", "1"])
        .ok()
        .lines();
    assert_eq!(one.len(), 1);
}

#[test]
fn add_and_rm_on_a_local_clone() {
    let mut kh = kh();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    let f = dir.join("a.events.csv");

    let r = kh
        .run(&[
            "event",
            "add",
            "a.events.csv",
            "Trip",
            "--start",
            "2026-10-01",
            "--type",
            "General",
        ])
        .ok()
        .json();
    assert_eq!(r["action"], "event.add");
    assert_eq!(r["id"], "Trip@2026-10-01");
    assert_eq!(
        read(&f),
        "name;type;start iso date;end iso date\nTrip;general;2026-10-01;2026-10-01\n"
    );
    kh.run(&[
        "event",
        "add",
        "a.events.csv",
        "Trip",
        "--start",
        "2026-11-01",
        "--end",
        "2026-11-03",
    ])
    .ok();

    // Two with the same name: ambiguous without --start.
    assert_eq!(
        kh.run(&["event", "rm", "a.events.csv", "Trip", "--yes"])
            .code,
        2
    );
    kh.run(&[
        "event",
        "rm",
        "a.events.csv",
        "Trip",
        "--start",
        "2026-10-01",
        "--yes",
    ])
    .ok();
    assert_eq!(
        read(&f),
        "name;type;start iso date;end iso date\nTrip;general;2026-11-01;2026-11-03\n"
    );
    assert_eq!(
        kh.run(&["event", "rm", "a.events.csv", "Nope", "--yes"])
            .code,
        5
    );
    // Without --yes and no tty a removal is refused.
    assert_eq!(kh.run(&["event", "rm", "a.events.csv", "Trip"]).code, 2);
}

#[test]
fn validates_input() {
    let kh = kh();
    let add = |args: &[&str]| {
        let mut a = vec!["event", "add", "a.events.csv"];
        a.extend_from_slice(args);
        kh.run(&a).code
    };
    assert_eq!(add(&["X", "--start", "tomorrow"]), 6);
    assert_eq!(add(&["X;Y", "--start", "2026-01-01"]), 6);
    assert_eq!(
        add(&["X", "--start", "2026-01-02", "--end", "2026-01-01"]),
        6
    );
    assert_eq!(add(&["X"]), 2);
    assert!(kh.gh.file("a.events.csv").is_none());
}
