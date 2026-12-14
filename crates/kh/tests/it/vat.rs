//! `kh vat` tests. Owner: D2.

use crate::business::seed_gh;

#[test]
fn quarter_by_default_and_explicit_periods() {
    let kh = seed_gh();
    let v = kh.run(&["vat"]).ok().json();
    assert_eq!(v["period"], "2026-Q4");
    assert_eq!(v["applicable"], true);
    assert_eq!(v["output_tax"], 13538);
    assert_eq!(v["payable"], 13538);
    assert_eq!(v["output"][0]["rate"], "19");
    let m = kh.run(&["vat", "--period", "2026-09"]).ok().json();
    assert_eq!(m["output_tax"], 0);
    assert_eq!(
        kh.run(&["vat", "--period", "2026"]).ok().json()["output_tax"],
        13538
    );
    assert_eq!(kh.run(&["vat", "--period", "2026-13"]).code, 2);
}
