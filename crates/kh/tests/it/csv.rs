//! `kh csv` tests. Owner: B1.

use crate::harness::{Kh, read};

const FILE: &str = "Name[title:X],Qty\nb,10\na,9\nc,100\n";

#[test]
fn show_filters_sorts_and_pages_on_github() {
    let kh = Kh::new();
    kh.gh.put_file("t.csv", FILE);
    let all = kh.run(&["csv", "show", "t.csv"]).ok().lines();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0]["kind"], "csv");
    assert_eq!(all[0]["id"], "b");
    assert_eq!(all[0]["values"]["Qty"], "10");
    assert_eq!(
        (all[0]["page"].as_u64(), all[0]["pages"].as_u64()),
        (Some(1), Some(1))
    );

    let sorted = kh
        .run(&["csv", "show", "t.csv", "--sort", "qty"])
        .ok()
        .lines();
    let ids: Vec<_> = sorted.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["a", "b", "c"]);
    let desc = kh
        .run(&["csv", "show", "t.csv", "--sort", "2:desc"])
        .ok()
        .lines();
    assert_eq!(desc[0]["id"], "c");

    let f = kh
        .run(&["csv", "show", "t.csv", "--filter", "name=A"])
        .ok()
        .lines();
    assert_eq!(f.len(), 1);
    assert_eq!(f[0]["row"], 2);
    assert_eq!(
        kh.run(&["csv", "show", "t.csv", "--filter", "zzz=1"]).code,
        2
    );
    assert_eq!(kh.run(&["csv", "show", "t.csv", "--sort", "1:up"]).code, 2);
    assert_eq!(kh.run(&["csv", "show", "none.csv"]).code, 5);
}

#[test]
fn pages_by_fifty() {
    let mut kh = Kh::new();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    let mut text = String::from("n\n");
    for i in 0..120 {
        text.push_str(&format!("{i}\n"));
    }
    std::fs::write(dir.join("n.csv"), text).unwrap();
    let p3 = kh
        .run(&["csv", "show", "n.csv", "--page", "3"])
        .ok()
        .lines();
    assert_eq!(p3.len(), 20);
    assert_eq!(p3[0]["pages"], 3);
    assert_eq!(p3[0]["total"], 120);
    assert_eq!(
        kh.run(&["csv", "show", "n.csv", "--page", "99"])
            .ok()
            .lines()
            .len(),
        20
    );
}

#[test]
fn add_appends_one_quoted_row_and_keeps_the_rest() {
    let mut kh = Kh::new();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    let f = dir.join("t.csv");
    std::fs::write(&f, "Name,Qty\r\nb,10").unwrap();
    let r = kh.run(&["csv", "add", "t.csv", "x,y", "7"]).ok().json();
    assert_eq!(r["action"], "csv.add");
    assert_eq!(read(&f), "Name,Qty\r\nb,10\r\n\"x,y\",7\r\n");
    kh.run(&["csv", "add", "t.csv", "only"]).ok();
    assert_eq!(read(&f), "Name,Qty\r\nb,10\r\n\"x,y\",7\r\nonly,\r\n");
    assert_eq!(kh.run(&["csv", "add", "t.csv", "1", "2", "3"]).code, 6);
    assert_eq!(kh.run(&["csv", "add", "none.csv", "1"]).code, 5);
    assert_eq!(kh.run(&["csv", "add", "t.csv"]).code, 2);
}

#[test]
fn add_on_github_commits_once() {
    let kh = Kh::new();
    kh.gh.put_file("t.csv", "a;b\n1;2\n");
    let r = kh.run(&["csv", "add", "t.csv", "3", "4"]).ok().json();
    assert!(r["commit"].is_string());
    assert_eq!(kh.gh.file("t.csv").unwrap(), "a;b\n1;2\n3;4\n");
}
