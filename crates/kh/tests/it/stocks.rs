//! `kh stocks` tests. Owner: B1.

use crate::harness::{Kh, read};

const FILE: &str = "timestamp,current value,invest\n10.01.2026 00:00:00,1000,1000\n10.02.2026 00:00:00,1100,\n10.03.2026 00:00:00,1300,200\n";
const NOW: &str = "2026-04-01T12:30:45+00:00[UTC]";

fn github() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    kh.gh.put_file("a.stocks.csv", FILE);
    kh
}

fn local() -> (Kh, std::path::PathBuf) {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    let dir = kh.local();
    std::fs::write(dir.join("a.stocks.csv"), FILE).unwrap();
    kh.set("KH_DIR", dir.to_str().unwrap());
    (kh, dir)
}

#[test]
fn show_lists_periods_on_github() {
    let kh = github();
    let rows = kh.run(&["stocks", "show", "a.stocks.csv"]).ok().lines();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2]["kind"], "stock_point");
    assert_eq!(rows[2]["id"], "M3/2026");
    assert_eq!(rows[2]["profit"], 100.0);
    let y = kh
        .run(&["stocks", "show", "a.stocks.csv", "--period", "yearly"])
        .ok()
        .lines();
    assert_eq!((y.len(), y[0]["id"].as_str()), (1, Some("2026")));
    let s = kh
        .run(&["stocks", "show", "a.stocks.csv", "--stats"])
        .ok()
        .json();
    assert_eq!(s["latest_value"], 1300.0);
}

#[test]
fn show_errors() {
    let kh = github();
    assert_eq!(kh.run(&["stocks", "show", "none.stocks.csv"]).code, 5);
    assert_eq!(kh.run(&["stocks", "show"]).code, 2);
    assert_eq!(
        kh.run(&["stocks", "show", "a.stocks.csv", "--period", "daily"])
            .code,
        2
    );
}

#[test]
fn add_commits_one_entry_on_github() {
    let kh = github();
    let o = kh
        .run(&["stocks", "add", "a.stocks.csv", "1400", "--invest", "50"])
        .ok()
        .json();
    assert_eq!(
        (o["action"].as_str(), o["path"].as_str()),
        (Some("stocks.add"), Some("a.stocks.csv"))
    );
    assert!(o["commit"].is_string());
    assert_eq!(
        kh.gh.file("a.stocks.csv").unwrap(),
        format!("{FILE}01.04.2026 12:30:45,1400,50\n")
    );
}

#[test]
fn add_at_creates_the_file_locally() {
    let (kh, dir) = local();
    let o = kh
        .run(&[
            "stocks",
            "add",
            "new.stocks.csv",
            "5",
            "--at",
            "2026-02-03 04:05:06",
        ])
        .ok()
        .json();
    assert_eq!(o["at"], "2026-02-03T04:05:06");
    assert_eq!(
        read(&dir.join("new.stocks.csv")),
        "timestamp,current value,invest\n03.02.2026 04:05:06,5,\n"
    );
    assert_eq!(
        kh.run(&["stocks", "add", "new.stocks.csv", "5", "--at", "soon"])
            .code,
        2
    );
    assert_eq!(kh.run(&["stocks", "add", "new.stocks.csv", "x"]).code, 2);
}

#[test]
fn forecast_projects_the_rest_of_the_year() {
    let (kh, _) = local();
    let f = kh.run(&["stocks", "forecast", "a.stocks.csv"]).ok().json();
    assert_eq!(f["kind"], "stock_forecast");
    assert_eq!(f["forecast"]["periods_remaining"], 8);
    assert_eq!(
        f["forecast"]["forecast_points"][0]["relative_label"],
        "M5/2026"
    );
    assert!(f["projection"]["year_end_value"].as_f64().unwrap() > 1300.0);
    let y = kh
        .run(&["stocks", "forecast", "a.stocks.csv", "--period", "yearly"])
        .ok()
        .json();
    assert!(y["forecast"].is_null(), "one yearly point: no forecast");
}

#[test]
fn dry_run_writes_nothing() {
    let (kh, dir) = local();
    kh.run(&["--dry-run", "stocks", "add", "a.stocks.csv", "9"])
        .ok();
    assert_eq!(read(&dir.join("a.stocks.csv")), FILE);
}
