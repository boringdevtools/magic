//! `kh sheet` tests. Owner: E3.

use crate::harness::{Kh, read};

const F: &str = "budget.sheet.csv";
const CSV: &str = "item,cost\nrent,800\nfood,200\ntotal,=SUM(B2:B3)\n";

fn local() -> (Kh, std::path::PathBuf) {
    let kh = Kh::new();
    let d = kh.local();
    std::fs::write(d.join(F), CSV).unwrap();
    (kh, d)
}

fn run(kh: &Kh, d: &std::path::Path, a: &[&str]) -> crate::harness::Run {
    let dir = d.to_str().unwrap();
    let mut v = vec!["--dir", dir];
    v.extend_from_slice(a);
    kh.run(&v)
}

#[test]
fn show_raw_and_eval() {
    let (kh, d) = local();
    let r = run(&kh, &d, &["sheet", "show", F]).ok();
    let l = r.lines();
    assert_eq!(l.len(), 8);
    assert_eq!(l[7]["cell"], "B4");
    assert_eq!(l[7]["input"], "=SUM(B2:B3)");
    assert!(l[7].get("value").is_none());
    let r = run(&kh, &d, &["sheet", "show", F, "--eval", "--range", "B4"]).ok();
    let l = r.lines();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0]["value"], 1000.0);
    assert_eq!(l[0]["display"], "1000");
}

#[test]
fn set_recalculates_and_writes_csv() {
    let (kh, d) = local();
    let r = run(&kh, &d, &["sheet", "set", F, "b2", "900"]).ok();
    assert_eq!(r.json()["action"], "sheet.set");
    assert_eq!(
        read(&d.join(F)),
        "item,cost\nrent,900\nfood,200\ntotal,=SUM(B2:B3)\n"
    );
    let r = run(&kh, &d, &["sheet", "show", F, "--eval", "--range", "B4"]).ok();
    assert_eq!(r.lines()[0]["value"], 1100.0);
}

#[test]
fn set_bad_cell_is_usage() {
    let (kh, d) = local();
    assert_eq!(run(&kh, &d, &["sheet", "set", F, "zz", "1"]).code, 2);
    assert_eq!(run(&kh, &d, &["sheet", "show", "a.csv"]).code, 2);
    assert_eq!(run(&kh, &d, &["sheet", "show", "nope.sheet.csv"]).code, 5);
}

#[test]
fn rows_and_cols_rewrite_formulas() {
    let (kh, d) = local();
    run(&kh, &d, &["sheet", "row", "add", F, "--at", "2"]).ok();
    assert!(read(&d.join(F)).contains("total,=SUM(B3:B4)"));
    run(&kh, &d, &["sheet", "row", "rm", F, "2", "--yes"]).ok();
    assert_eq!(read(&d.join(F)), CSV);
    run(&kh, &d, &["sheet", "col", "add", F, "--at", "A"]).ok();
    assert!(read(&d.join(F)).contains(",total,=SUM(C2:C3)"));
    run(&kh, &d, &["sheet", "col", "rm", F, "A", "--yes"]).ok();
    assert_eq!(read(&d.join(F)), CSV);
}

#[test]
fn rm_without_yes_off_tty_is_usage() {
    let (kh, d) = local();
    assert_eq!(run(&kh, &d, &["sheet", "row", "rm", F, "2"]).code, 2);
}

#[test]
fn format_writes_sidecar_and_display() {
    let (kh, d) = local();
    run(
        &kh,
        &d,
        &[
            "sheet",
            "format",
            F,
            "B",
            "--as",
            "currency",
            "--currency",
            "USD",
            "--width",
            "90",
        ],
    )
    .ok();
    let side = read(&d.join("budget.sheet.json"));
    assert!(
        side.contains("\"B\"") && side.contains("currency") && side.contains("USD"),
        "{side}"
    );
    let r = run(&kh, &d, &["sheet", "show", F, "--eval", "--range", "B2"]).ok();
    assert_eq!(r.lines()[0]["display"], "$800.00");
    run(&kh, &d, &["sheet", "format", F, "B", "--clear"]).ok();
    assert!(!d.join("budget.sheet.json").exists());
    assert_eq!(run(&kh, &d, &["sheet", "format", F, "B"]).code, 2);
}

#[test]
fn github_backend_set() {
    let kh = Kh::new();
    kh.gh.put_file(F, CSV);
    kh.run(&["sheet", "set", F, "B2", "5"]).ok();
    assert_eq!(
        kh.gh.file(F).unwrap(),
        "item,cost\nrent,5\nfood,200\ntotal,=SUM(B2:B3)\n"
    );
}

#[test]
fn hostile_arguments_are_usage_errors() {
    let (kh, d) = local();
    for a in [
        &["sheet", "col", "rm", F, "ZZZZZZZZZZZZZZZZZZZZ", "--yes"][..],
        &[
            "sheet",
            "row",
            "add",
            F,
            "--at",
            "1",
            "--count",
            "4000000000",
        ],
        &[
            "sheet",
            "row",
            "rm",
            F,
            "2",
            "--count",
            "18446744073709551615",
            "--yes",
        ],
        &[
            "sheet", "format", F, "B", "--as", "number", "--width", "nan",
        ],
        &["sheet", "row", "add", F],
        &["sheet", "col", "add", F],
    ] {
        assert_eq!(run(&kh, &d, a).code, 2, "{a:?}");
    }
    assert_eq!(
        run(
            &kh,
            &d,
            &["sheet", "row", "rm", "nope.sheet.csv", "1", "--yes"]
        )
        .code,
        5
    );
    assert!(!d.join("nope.sheet.csv").exists());
    let r = run(&kh, &d, &["sheet", "show", F, "--range", "A1:XFD1048576"]).ok();
    assert_eq!(r.lines().len(), 8);
}
