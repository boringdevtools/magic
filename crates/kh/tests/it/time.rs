//! `kh time` tests. Owner: B1.

use crate::harness::{Kh, read};

const FILE: &str =
    "iso date;time\n2026-09-22;08:00,17:00\n2026-09-21;09:00,10:00\n2026-09-14;09:00,10:00\n";

fn kh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", "2026-09-23T10:30:00Z");
    kh
}

#[test]
fn start_stop_round_trip_on_github() {
    let kh = kh();
    kh.gh.put_file("w.timetracking.csv", FILE);
    let r = kh.run(&["time", "start", "w.timetracking.csv"]).ok().json();
    assert_eq!(
        (r["action"].as_str(), r["at"].as_str()),
        (Some("time.start"), Some("10:30"))
    );
    assert_eq!(
        kh.gh.file("w.timetracking.csv").unwrap(),
        format!(
            "iso date;time\n2026-09-23;10:30\n{}",
            &FILE["iso date;time\n".len()..]
        )
    );
    assert_eq!(kh.run(&["time", "start", "w.timetracking.csv"]).code, 6);

    let st = kh
        .run(&["time", "status", "w.timetracking.csv"])
        .ok()
        .json();
    assert_eq!(
        (st["running"].as_bool(), st["since"].as_str()),
        (Some(true), Some("10:30"))
    );
    assert_eq!(st["minutes"], 0);

    kh.run(&["time", "stop", "w.timetracking.csv"]).ok();
    assert!(
        kh.gh
            .file("w.timetracking.csv")
            .unwrap()
            .contains("2026-09-23;10:30,10:30\n")
    );
    assert_eq!(kh.run(&["time", "stop", "w.timetracking.csv"]).code, 6);
}

#[test]
fn show_week_and_pause_on_a_local_clone() {
    let mut kh = kh();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    let f = dir.join("w.timetracking.csv");
    std::fs::write(&f, FILE).unwrap();

    let all = kh.run(&["time", "show", "w.timetracking.csv"]).ok().lines();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0]["id"], "2026-09-22");
    assert_eq!(all[0]["minutes"], 540);
    assert_eq!(all[0]["duration"], "9h 0m");

    // Week of Wed 2026-09-23: Monday 09-21 to Sunday 09-27.
    let week = kh
        .run(&["time", "show", "w.timetracking.csv", "--week"])
        .ok()
        .lines();
    assert_eq!(week.len(), 3);
    assert_eq!(week[2]["kind"], "week");
    assert_eq!(week[2]["minutes"], 600);
    assert_eq!(week[2]["from"], "2026-09-21");

    // Pause works on today's entry only.
    assert_eq!(
        kh.run(&["time", "pause", "w.timetracking.csv", "30"]).code,
        6
    );
    std::fs::write(&f, "iso date;time\n2026-09-23;08:00,17:00\n").unwrap();
    kh.run(&["time", "pause", "w.timetracking.csv", "60"]).ok();
    assert_eq!(
        read(&f),
        "iso date;time\n2026-09-23;08:00,12:00,13:00,17:00\n"
    );
}

#[test]
fn start_creates_the_file_and_missing_files_are_not_found() {
    let mut kh = kh();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    assert_eq!(kh.run(&["time", "show", "x.timetracking.csv"]).code, 5);
    assert_eq!(kh.run(&["time", "stop", "x.timetracking.csv"]).code, 5);
    kh.run(&["time", "start", "x.timetracking.csv"]).ok();
    assert_eq!(
        read(&dir.join("x.timetracking.csv")),
        "iso date;time\n2026-09-23;10:30\n"
    );
    assert_eq!(
        kh.run(&["time", "pause", "x.timetracking.csv", "0"]).code,
        2
    );
}
