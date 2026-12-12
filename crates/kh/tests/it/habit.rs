//! `kh habit` tests. Owner: B1.

use crate::harness::{read, Kh};

const NOW: &str = "2026-09-23T10:30:00Z";
const CSV: &str = "iso date;goal reached\n2026-09-19;x\n2026-09-21;x\n2026-09-22;x";

fn kh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    kh
}

#[test]
fn check_on_github_updates_the_file_and_reports_streaks() {
    let kh = kh();
    kh.gh.put_file("run.habit.csv", CSV);
    let r = kh
        .run(&["habit", "check", "run.habit.csv", "--json"])
        .ok()
        .json();
    assert_eq!(r["action"], "habit.check");
    assert_eq!(r["id"], "2026-09-23");
    assert_eq!(r["current_streak"], 3);
    assert_eq!(r["checked_today"], true);
    assert!(r["commit"].is_string());
    assert_eq!(
        kh.gh.file("run.habit.csv").unwrap(),
        "iso date;goal reached\n2026-09-19;x\n2026-09-21;x\n2026-09-22;x\n2026-09-23;x"
    );
    // Checking again changes nothing.
    let again = kh.run(&["habit", "check", "run.habit.csv"]).ok().json();
    assert!(again.get("commit").is_none());
}

#[test]
fn uncheck_and_show_and_list_on_a_local_clone() {
    let mut kh = kh();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    std::fs::write(dir.join("run.habit.csv"), CSV).unwrap();
    std::fs::write(dir.join("notes.md"), "x").unwrap();

    let list = kh.run(&["habit", "list"]).ok().lines();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["kind"], "habit");
    assert_eq!(list[0]["id"], "run");
    assert_eq!(list[0]["current_streak"], 2);
    assert_eq!(list[0]["checked_today"], false);

    let show = kh.run(&["habit", "show", "run.habit.csv"]).ok().json();
    assert_eq!(show["total"], 3);
    assert_eq!(show["week_streak"], 2);
    assert_eq!(show["dates"][0], "2026-09-19");

    let r = kh
        .run(&["habit", "uncheck", "run.habit.csv", "--date", "2026-09-22"])
        .ok()
        .json();
    assert_eq!(r["action"], "habit.uncheck");
    assert_eq!(r["current_streak"], 0);
    assert_eq!(
        read(&dir.join("run.habit.csv")),
        "iso date;goal reached\n2026-09-19;x\n2026-09-21;x"
    );
}

#[test]
fn errors_use_the_stable_exit_codes() {
    let kh = kh();
    assert_eq!(kh.run(&["habit", "uncheck", "none.habit.csv"]).code, 5);
    kh.gh.put_file("run.habit.csv", CSV);
    assert_eq!(
        kh.run(&["habit", "check", "run.habit.csv", "--date", "soon"])
            .code,
        2
    );
    assert_eq!(kh.run(&["habit", "check"]).code, 2);
    let dry = kh
        .run(&["--dry-run", "habit", "check", "run.habit.csv"])
        .ok();
    assert_eq!(dry.lines()[0]["current_streak"], 3);
    assert_eq!(kh.gh.file("run.habit.csv").unwrap(), CSV);
}
