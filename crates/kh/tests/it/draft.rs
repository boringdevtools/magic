//! `kh draft` tests. Owner: D2.

use crate::business::{B, seed_gh, seed_local};
use crate::harness::read;

const ID: &str = "01M5KA3Q00W16BGNTZ49EKRX27";

fn commits(kh: &crate::harness::Kh) -> usize {
    kh.gh.count("POST", "/repos/me/notes/git/commits")
        + kh.gh.count("PUT", "/repos/me/notes/contents")
}

#[test]
fn list_and_show_with_totals() {
    let kh = seed_gh();
    let l = kh.run(&["draft", "list"]).ok().lines();
    assert_eq!(l.len(), 1);
    assert_eq!(
        (l[0]["kind"].as_str(), l[0]["id"].as_str()),
        (Some("draft"), Some(ID))
    );
    assert_eq!(l[0]["gross"], 84788);
    let s = kh.run(&["draft", "show", ID]).ok().json();
    assert_eq!(s["totals"]["net"], 71250);
    assert_eq!(kh.run(&["draft", "show", "nope"]).code, 5);
}

#[test]
fn issue_dry_run_prints_number_and_totals_and_writes_nothing() {
    let (kh, dir) = seed_local();
    let r = kh.run(&["--dry-run", "draft", "issue", ID, "--json"]).ok();
    let lines = r.lines();
    assert_eq!(lines[0]["action"], "draft.issue");
    assert_eq!(lines[0]["number"], "RE-2026-0002");
    assert_eq!(lines[0]["totals"]["gross"], 84788);
    assert!(lines[0].get("commit").is_none());
    // the held-back changes: create the invoice, delete the draft
    let ops: Vec<_> = lines[1..]
        .iter()
        .map(|l| (l["op"].as_str().unwrap(), l["path"].as_str().unwrap()))
        .collect();
    assert!(
        ops.contains(&("put", ".kh/business/invoices/2026/RE-2026-0002.yaml")),
        "{ops:?}"
    );
    assert!(
        ops.contains(&(
            "delete",
            ".kh/business/drafts/01M5KA3Q00W16BGNTZ49EKRX27.yaml"
        )),
        "{ops:?}"
    );
    assert!(dir.join(format!("{B}/drafts/{ID}.yaml")).exists());
    assert!(
        !dir.join(format!("{B}/invoices/2026/RE-2026-0002.yaml"))
            .exists()
    );
}

#[test]
fn issue_is_one_commit_and_the_second_try_finds_no_draft() {
    let kh = seed_gh();
    let before = commits(&kh);
    let r = kh.run(&["draft", "issue", ID]).ok().json();
    assert_eq!(r["number"], "RE-2026-0002");
    assert_eq!(r["path"], format!("{B}/invoices/2026/RE-2026-0002.yaml"));
    assert_eq!(r["warnings"].as_array().unwrap().len(), 0);
    assert_eq!(commits(&kh), before + 1);
    assert!(
        kh.gh
            .file(&format!("{B}/invoices/2026/RE-2026-0002.yaml"))
            .is_some()
    );
    assert!(kh.gh.file(&format!("{B}/drafts/{ID}.yaml")).is_none());
    // the first invoice is untouched
    assert!(
        kh.gh
            .file(&format!("{B}/invoices/2026/RE-2026-0001.yaml"))
            .is_some()
    );
    assert_eq!(kh.run(&["draft", "issue", ID]).code, 6);
}

#[test]
fn issue_warnings_need_yes() {
    let (kh, dir) = seed_local();
    // before the latest invoice of the year: out of order
    let r = kh.run(&["draft", "issue", ID, "--date", "2026-10-01"]);
    assert_eq!(r.code, 2, "{r:?}");
    assert!(r.stderr.contains("out of order"), "{}", r.stderr);
    assert!(dir.join(format!("{B}/drafts/{ID}.yaml")).exists());
    let r = kh
        .run(&["draft", "issue", ID, "--date", "2026-10-01", "--yes"])
        .ok()
        .json();
    assert_eq!(r["warnings"].as_array().unwrap().len(), 1);
    assert_eq!(kh.run(&["draft", "issue", ID, "--date", "x"]).code, 6);
}

#[test]
fn save_rm_credit_and_from_offer() {
    let (kh, dir) = seed_local();
    let f = kh.home.path().join("d.yaml");
    std::fs::write(
        &f,
        "client: acme-gmbh\nservice_date: 2026-11-01\nlines:\n  - description: Extra\n    quantity: \"1\"\n    unit: C62\n    unit_price: 10000\n    vat_category: S\n    vat_rate: \"19\"\n",
    )
    .unwrap();
    let r = kh
        .run(&["draft", "save", "--from", f.to_str().unwrap()])
        .ok()
        .json();
    let id = r["id"].as_str().unwrap().to_string();
    assert!(read(&dir.join(format!("{B}/drafts/{id}.yaml"))).contains("kind: invoice"));
    // stdin form, unknown client = invalid
    let bad = kh.run_stdin(
        &["draft", "save", "--stdin"],
        Some("client: nobody\nlines: []\n"),
    );
    assert_eq!(bad.code, 6, "{bad:?}");
    assert_eq!(kh.run(&["draft", "save"]).code, 2);

    // rm needs --yes
    assert_eq!(kh.run(&["draft", "rm", &id]).code, 2);
    kh.run(&["draft", "rm", &id, "--yes"]).ok();
    assert!(!dir.join(format!("{B}/drafts/{id}.yaml")).exists());

    // the shared fixture invoice has no service date, which a credit note draft copies
    let inv = dir.join(format!("{B}/invoices/2026/RE-2026-0001.yaml"));
    let t = read(&inv).replace(
        "project: website\n",
        "project: website\nservice_date: 2026-10-20\n",
    );
    std::fs::write(&inv, t).unwrap();
    let c = kh.run(&["draft", "credit", "RE-2026-0001"]).ok().json();
    assert_eq!(c["corrects"], "RE-2026-0001");
    // a second open credit note draft for the same invoice is refused
    assert_eq!(kh.run(&["draft", "credit", "RE-2026-0001"]).code, 6);
    assert_eq!(kh.run(&["draft", "credit", "RE-9"]).code, 6);

    let o = kh.run(&["draft", "from-offer", "AN-2026-001"]).ok().json();
    assert_eq!(o["action"], "draft.from-offer");
    // issuing the credit note takes the next number of the invoice series
    let i = kh
        .run(&["draft", "issue", c["id"].as_str().unwrap(), "--yes"])
        .ok()
        .json();
    assert_eq!(i["doc"], "credit-note");
    assert_eq!(i["number"], "RE-2026-0002");
}

#[test]
fn from_time_and_from_retainer() {
    let (kh, dir) = seed_local();
    // the fixture time entry is billed already
    assert_eq!(kh.run(&["draft", "from-time", "acme-gmbh"]).code, 6);
    assert_eq!(kh.run(&["draft", "from-time", "nobody"]).code, 5);
    std::fs::write(
        dir.join(format!("{B}/time/2026-11.jsonl")),
        "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWD09\",\"date\":\"2026-11-03\",\"minutes\":120,\"client\":\"acme-gmbh\",\"project\":\"website\",\"note\":\"Work\"}\n",
    )
    .unwrap();
    assert_eq!(
        kh.run(&["draft", "from-time", "acme-gmbh", "--month", "2026-10"])
            .code,
        6
    );
    let r = kh
        .run(&[
            "draft",
            "from-time",
            "acme-gmbh",
            "--project",
            "website",
            "--month",
            "2026-11",
        ])
        .ok()
        .json();
    let d = read(&dir.join(format!("{B}/drafts/{}.yaml", r["id"].as_str().unwrap())));
    assert!(
        d.contains("unit_price: 9500") && d.contains("quantity: \"2.00\""),
        "{d}"
    );
    // time in a draft is not offered again
    assert_eq!(kh.run(&["draft", "from-time", "acme-gmbh"]).code, 6);

    std::fs::write(
        dir.join(format!("{B}/clients/acme-gmbh/projects/care.yaml")),
        "client: acme-gmbh\nname: Care\nstatus: active\nretainer:\n  amount: 50000\n  interval: monthly\n  next_date: 2026-11-15\n  description: Care\n",
    )
    .unwrap();
    let r = kh.run(&["draft", "from-retainer", "care"]).ok().json();
    let d = read(&dir.join(format!("{B}/drafts/{}.yaml", r["id"].as_str().unwrap())));
    assert!(d.contains("from_retainer: 2026-11-15"), "{d}");
    // issuing it advances the retainer in the same commit
    kh.run(&["draft", "issue", r["id"].as_str().unwrap(), "--yes"])
        .ok();
    let p = read(&dir.join(format!("{B}/clients/acme-gmbh/projects/care.yaml")));
    assert!(p.contains("next_date: 2026-12-15"), "{p}");
}
