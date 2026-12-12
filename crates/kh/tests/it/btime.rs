//! `kh btime` tests. Owner: D1.

use crate::business::{B, seed_gh, seed_local};
use crate::harness::read;

const COMMITS: &str = "/repos/me/notes/git/commits";

#[test]
fn add_and_list_on_github() {
    let kh = seed_gh();
    let r = kh
        .run(&[
            "btime",
            "add",
            "acme-gmbh",
            "1:30",
            "--project",
            "website",
            "--date",
            "2026-11-09",
            "--note",
            "Review",
        ])
        .ok()
        .json();
    assert_eq!(r["action"], "btime.add");
    assert_eq!(r["path"], format!("{B}/time/2026-11.jsonl"));
    let l = kh.gh.file(&format!("{B}/time/2026-11.jsonl")).unwrap();
    assert!(
        l.contains("\"minutes\":90") && l.contains("\"note\":\"Review\""),
        "{l}"
    );

    let all = kh.run(&["btime", "list"]).ok().lines();
    assert_eq!(all.len(), 2);
    let un = kh.run(&["btime", "list", "--unbilled"]).ok().lines();
    assert_eq!(un.len(), 1);
    assert_eq!(
        (un[0]["minutes"].as_i64(), un[0]["kind"].as_str()),
        (Some(90), Some("time"))
    );
    assert_eq!(
        kh.run(&["btime", "list", "--month", "2026-10"])
            .ok()
            .lines()
            .len(),
        1
    );
    assert_eq!(
        kh.run(&["btime", "list", "--client", "other"])
            .ok()
            .lines()
            .len(),
        0
    );

    // bad duration, empty note, unknown client, unknown project
    assert_eq!(
        kh.run(&["btime", "add", "acme-gmbh", "abc", "--note", "x"])
            .code,
        6
    );
    assert_eq!(
        kh.run(&["btime", "add", "acme-gmbh", "1", "--note", " "])
            .code,
        6
    );
    assert_eq!(
        kh.run(&["btime", "add", "nope", "1", "--note", "x"]).code,
        5
    );
    assert_eq!(
        kh.run(&[
            "btime",
            "add",
            "acme-gmbh",
            "1",
            "--note",
            "x",
            "--project",
            "zzz"
        ])
        .code,
        6
    );
}

#[test]
fn timer_start_status_stop_is_one_commit_on_github() {
    let mut kh = seed_gh();
    kh.set("KH_NOW", "2026-11-10T08:00:00Z");
    let s = kh.run(&["btime", "timer", "status"]).ok().json();
    assert_eq!(s["running"], false);
    kh.run(&[
        "btime",
        "timer",
        "start",
        "acme-gmbh",
        "--project",
        "website",
        "--note",
        "Pairing",
    ])
    .ok();
    let running = format!("{B}/time/running.yaml");
    assert!(kh.gh.file(&running).unwrap().contains("client: acme-gmbh"));
    assert_eq!(kh.run(&["btime", "timer", "start", "acme-gmbh"]).code, 6);

    kh.set("KH_NOW", "2026-11-10T09:30:00Z");
    let s = kh.run(&["btime", "timer", "status"]).ok().json();
    assert_eq!(
        (s["running"].as_bool(), s["minutes"].as_i64()),
        (Some(true), Some(90))
    );

    let before = kh.gh.count("POST", COMMITS);
    let r = kh.run(&["btime", "timer", "stop"]).ok().json();
    assert_eq!(r["action"], "btime.timer.stop");
    assert_eq!(
        kh.gh.count("POST", COMMITS),
        before + 1,
        "append + delete = one commit"
    );
    assert!(kh.gh.file(&running).is_none());
    let l = kh.gh.file(&format!("{B}/time/2026-11.jsonl")).unwrap();
    assert!(
        l.contains("\"minutes\":90")
            && l.contains("\"note\":\"Pairing\"")
            && l.contains("\"date\":\"2026-11-10\""),
        "{l}"
    );
    assert_eq!(kh.run(&["btime", "timer", "stop"]).code, 5);
}

#[test]
fn timer_cancel_and_stop_note_on_a_local_clone() {
    let (mut kh, dir) = seed_local();
    kh.set("KH_NOW", "2026-11-10T08:00:00Z");
    kh.run(&["btime", "timer", "start", "acme-gmbh"]).ok();
    let running = dir.join(format!("{B}/time/running.yaml"));
    assert!(running.exists());
    kh.run(&["btime", "timer", "cancel"]).ok();
    assert!(!running.exists());
    assert_eq!(kh.run(&["btime", "timer", "cancel"]).code, 5);

    kh.run(&["btime", "timer", "start", "acme-gmbh"]).ok();
    kh.set("KH_NOW", "2026-11-10T08:20:00Z");
    // the entry needs a note
    assert_eq!(kh.run(&["btime", "timer", "stop"]).code, 6);
    assert!(running.exists());
    kh.run(&["btime", "timer", "stop", "--note", "Calls"]).ok();
    assert!(!running.exists());
    let l = read(&dir.join(format!("{B}/time/2026-11.jsonl")));
    assert!(l.contains("\"minutes\":20") && l.contains("Calls"), "{l}");
}
