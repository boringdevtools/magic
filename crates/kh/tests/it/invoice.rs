//! `kh invoice` tests. Owner: D2.

use crate::business::{B, seed_gh, seed_local};

#[test]
fn list_show_and_filters() {
    let kh = seed_gh();
    let l = kh.run(&["invoice", "list"]).ok().lines();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0]["id"], "RE-2026-0001");
    assert_eq!(l[0]["state"], "paid");
    assert_eq!(l[0]["gross"], 84788);
    assert!(
        kh.run(&["invoice", "list", "--year", "2025"])
            .ok()
            .lines()
            .is_empty()
    );
    assert!(
        kh.run(&["invoice", "list", "--status", "open"])
            .ok()
            .lines()
            .is_empty()
    );
    assert_eq!(
        kh.run(&["invoice", "list", "--status", "paid"])
            .ok()
            .lines()
            .len(),
        1
    );

    let s = kh.run(&["invoice", "show", "RE-2026-0001"]).ok().json();
    assert_eq!(s["invoice"]["totals"]["gross"], 84788);
    assert_eq!(s["payments"].as_array().unwrap().len(), 1);
    assert_eq!(kh.run(&["invoice", "show", "AN-2026-001"]).code, 5);
}

#[test]
fn xml_and_gaps() {
    let (kh, dir) = seed_local();
    let g = kh.run(&["invoice", "gaps", "RE-2026-0001"]).ok().lines();
    assert!(g.iter().all(|x| x["kind"] == "gap"));
    let r = kh
        .run(&["invoice", "xml", "RE-2026-0001", "--format", "ubl"])
        .ok();
    assert!(
        r.stdout.contains("<Invoice") && r.stdout.contains("RE-2026-0001"),
        "{}",
        r.stdout
    );
    let out = dir.join("x.xml");
    let o = kh
        .run(&[
            "invoice",
            "xml",
            "RE-2026-0001",
            "--format",
            "cii",
            "--guideline",
            "en16931",
            "-o",
            out.to_str().unwrap(),
        ])
        .ok()
        .json();
    assert_eq!(o["action"], "invoice.xml");
    let again = [
        "invoice",
        "xml",
        "RE-2026-0001",
        "--format",
        "ubl",
        "-o",
        out.to_str().unwrap(),
    ];
    assert_eq!(kh.run(&again).code, 2);
    let dry = dir.join("dry.xml");
    let mut d = vec!["--dry-run"];
    d.extend(&again[..5]);
    d.extend(["-o", dry.to_str().unwrap()]);
    assert_eq!(kh.run(&d).ok().json()["dry_run"], true);
    assert!(!dry.exists());
    assert!(
        std::fs::read_to_string(&out)
            .unwrap()
            .contains("CrossIndustryInvoice")
    );
    // bad format, guideline on ubl, an offer
    assert_eq!(
        kh.run(&["invoice", "xml", "RE-2026-0001", "--format", "pdf"])
            .code,
        2
    );
    assert_eq!(
        kh.run(&[
            "invoice",
            "xml",
            "RE-2026-0001",
            "--format",
            "ubl",
            "--guideline",
            "xrechnung"
        ])
        .code,
        2
    );
    assert_eq!(
        kh.run(&["invoice", "xml", "AN-2026-001", "--format", "ubl"])
            .code,
        5
    );
    assert!(
        !dir.join(format!("{B}/invoices/2026/RE-2026-0001.xml"))
            .exists()
    );
}
