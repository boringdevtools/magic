//! `kh consumption` tests. Owner: B1.

use crate::harness::{Kh, read};

const FILE: &str = "created,Gas[unit:m3]\n2025-01-01,100\n2025-01-02,110\n2025-02-01,140";
const NOW: &str = "2025-02-02T08:00:00+00:00[UTC]";

fn github() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    kh.gh.put_file("g.consumption.csv", FILE);
    kh
}

fn local() -> (Kh, std::path::PathBuf) {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    let dir = kh.local();
    std::fs::write(dir.join("g.consumption.csv"), FILE).unwrap();
    kh.set("KH_DIR", dir.to_str().unwrap());
    (kh, dir)
}

#[test]
fn show_per_year_and_month() {
    let kh = github();
    let y = kh
        .run(&["consumption", "show", "g.consumption.csv"])
        .ok()
        .lines();
    assert_eq!(y.len(), 1);
    assert_eq!(
        (y[0]["kind"].as_str(), y[0]["id"].as_str()),
        (Some("consumption_year"), Some("2025"))
    );
    assert_eq!(y[0]["total"]["Gas"], 40.0);
    assert_eq!(y[0]["days"], 32);
    let m = kh
        .run(&["consumption", "show", "g.consumption.csv", "--year", "2025"])
        .ok()
        .lines();
    assert_eq!(
        m.iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["2025-01", "2025-02"]
    );
    // 10 on Jan 2, then 30 spread over Jan 3 .. Feb 1 (29 of those days are in January)
    assert_eq!(m[0]["total"]["Gas"], 39.0);
    assert_eq!(m[1]["total"]["Gas"], 1.0);
}

#[test]
fn show_errors() {
    let kh = github();
    assert_eq!(
        kh.run(&["consumption", "show", "x.consumption.csv"]).code,
        5
    );
    assert_eq!(kh.run(&["consumption", "show"]).code, 2);
}

#[test]
fn add_writes_the_whole_table_back_on_github() {
    let kh = github();
    let o = kh
        .run(&[
            "consumption",
            "add",
            "g.consumption.csv",
            "Gas=150,5",
            "--date",
            "2025-02-02",
        ])
        .ok()
        .json();
    assert_eq!(
        (o["action"].as_str(), o["id"].as_str()),
        (Some("consumption.add"), Some("2025-02-02"))
    );
    let got = kh.gh.file("g.consumption.csv").unwrap();
    // gaps of the old file were interpolated, like the UI does
    assert!(
        got.starts_with("created,Gas[unit:m3]\n2025-01-01,100\n2025-01-02,110\n2025-01-03,111"),
        "{got}"
    );
    assert!(got.ends_with("2025-02-01,140\n2025-02-02,150.500"), "{got}");
}

#[test]
fn add_defaults_to_today_and_rejects_bad_input_locally() {
    let (kh, dir) = local();
    kh.run(&["consumption", "add", "g.consumption.csv", "Gas=141"])
        .ok();
    assert!(read(&dir.join("g.consumption.csv")).ends_with("2025-02-01,140\n2025-02-02,141"));
    assert_eq!(
        kh.run(&["consumption", "add", "g.consumption.csv", "Gas=1"])
            .code,
        6,
        "duplicate day"
    );
    assert_eq!(
        kh.run(&[
            "consumption",
            "add",
            "g.consumption.csv",
            "Strom=1",
            "--date",
            "2025-03-01"
        ])
        .code,
        6
    );
    assert_eq!(
        kh.run(&["consumption", "add", "g.consumption.csv", "Gas"])
            .code,
        2
    );
    assert_eq!(
        kh.run(&["consumption", "add", "g.consumption.csv", "Gas=x"])
            .code,
        2
    );
    assert_eq!(kh.run(&["consumption", "add", "g.consumption.csv"]).code, 2);
    assert_eq!(
        kh.run(&["consumption", "add", "none.consumption.csv", "Gas=1"])
            .code,
        5
    );
}

#[test]
fn columns_add_and_rm() {
    let (kh, dir) = local();
    let f = dir.join("g.consumption.csv");
    std::fs::write(&f, "created,Gas[unit:m3]\n2025-01-01,100\n2025-01-02,110").unwrap();
    let o = kh
        .run(&[
            "consumption",
            "col",
            "add",
            "g.consumption.csv",
            "Strom",
            "--unit",
            "kWh",
            "--target",
            "3500",
            "--title",
            "Power",
        ])
        .ok()
        .json();
    assert_eq!(
        (o["action"].as_str(), o["id"].as_str()),
        (Some("consumption.col.add"), Some("Strom"))
    );
    assert_eq!(
        read(&f),
        "created,Gas[unit:m3],Strom[title:Power;unit:kWh;yearlyTarget:3500]\n2025-01-01,100,\n2025-01-02,110,"
    );
    assert_eq!(
        kh.run(&["consumption", "col", "add", "g.consumption.csv", "Strom"])
            .code,
        6
    );
    assert_eq!(
        kh.run(&["consumption", "col", "add", "g.consumption.csv", "a,b"])
            .code,
        6
    );

    // destructive: needs --yes without a tty
    assert_eq!(
        kh.run(&["consumption", "col", "rm", "g.consumption.csv", "Gas"])
            .code,
        2
    );
    assert!(read(&f).contains("Gas"));
    kh.run(&[
        "--yes",
        "consumption",
        "col",
        "rm",
        "g.consumption.csv",
        "Gas",
    ])
    .ok();
    assert_eq!(
        read(&f),
        "created,Strom[title:Power;unit:kWh;yearlyTarget:3500]\n2025-01-01,\n2025-01-02,"
    );
    assert_eq!(
        kh.run(&[
            "--yes",
            "consumption",
            "col",
            "rm",
            "g.consumption.csv",
            "Gas"
        ])
        .code,
        5
    );
}
