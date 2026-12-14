//! `kh payment` tests. Owner: D1.

use crate::business::{B, seed_gh, seed_local};
use crate::harness::read;

#[test]
fn add_and_list_on_github() {
    let kh = seed_gh();
    kh.gh.remove_file(&format!("{B}/payments/2026.jsonl"));
    let r = kh
        .run(&[
            "payment",
            "add",
            "RE-2026-0001",
            "500",
            "--date",
            "2026-11-06",
            "--method",
            "bank",
            "--ref",
            "x1",
        ])
        .ok()
        .json();
    assert_eq!(r["action"], "payment.add");
    assert_eq!(r["path"], format!("{B}/payments/2026.jsonl"));
    let l = kh.gh.file(&format!("{B}/payments/2026.jsonl")).unwrap();
    assert!(
        l.contains("\"amount\":50000") && l.contains("\"ref\":\"x1\""),
        "{l}"
    );

    // `open` pays what is left: 847.88 - 500.00
    kh.run(&["payment", "add", "RE-2026-0001", "open"]).ok();
    let list = kh.run(&["payment", "list"]).ok().lines();
    assert_eq!(list.len(), 2);
    assert_eq!(list[1]["amount"], 34788);
    assert_eq!(list[1]["date"], "2026-11-10");
    assert_eq!(list[0]["kind"], "payment");
    assert_eq!(
        kh.run(&["payment", "list", "--invoice", "RE-2026-9999"])
            .ok()
            .lines()
            .len(),
        0
    );
    assert_eq!(
        kh.run(&["payment", "list", "--invoice", "RE-2026-0001"])
            .ok()
            .lines()
            .len(),
        2
    );
}

#[test]
fn overpayment_needs_yes_and_bad_input_is_refused() {
    let (kh, dir) = seed_local();
    // the fixture invoice is paid in full
    let r = kh.run(&["payment", "add", "RE-2026-0001", "1.200,50"]);
    assert_eq!(r.code, 2, "{r:?}");
    kh.run(&["--yes", "payment", "add", "RE-2026-0001", "1.200,50"])
        .ok();
    let l = read(&dir.join(format!("{B}/payments/2026.jsonl")));
    assert!(l.contains("\"amount\":120050"), "{l}");

    assert_eq!(
        kh.run(&["payment", "add", "RE-2026-0001", "12,345"]).code,
        6
    );
    assert_eq!(kh.run(&["payment", "add", "RE-2026-0001", "0"]).code, 6);
    assert_eq!(
        kh.run(&[
            "--yes",
            "payment",
            "add",
            "RE-2026-0001",
            "5",
            "--date",
            "2026-02-31"
        ])
        .code,
        6
    );
    assert_eq!(
        kh.run(&["--yes", "payment", "add", "RE-2026-0042", "5"])
            .code,
        5
    );
    // a credit note or an offer number is not an invoice
    assert_eq!(
        kh.run(&["--yes", "payment", "add", "AN-2026-001", "5"])
            .code,
        5
    );
}
