//! `kh contract` tests. Owner: D2.

use crate::business::{B, seed_gh, seed_local};

const Y: &str = "kind: nda\ntitle: NDA 2026\nstart: 2026-11-01\nend: 2027-10-31\nnotice: 30\n";

#[test]
fn save_with_pdf_list_show_rm_on_github() {
    let kh = seed_gh();
    let pdf = kh.home.path().join("c.pdf");
    std::fs::write(&pdf, b"%PDF-1.4 contract").unwrap();
    let f = kh.home.path().join("c.yaml");
    std::fs::write(&f, Y).unwrap();
    let r = kh
        .run(&[
            "contract",
            "save",
            "acme-gmbh",
            "--from",
            f.to_str().unwrap(),
            "--pdf",
            pdf.to_str().unwrap(),
        ])
        .ok()
        .json();
    let id = r["id"].as_str().unwrap();
    let base = format!("{B}/clients/acme-gmbh/contracts/{id}");
    assert!(
        kh.gh
            .file(&format!("{base}.yaml"))
            .unwrap()
            .contains("notice_period_days: 30")
    );
    assert_eq!(
        kh.gh.file(&format!("{base}.pdf")).as_deref(),
        Some("%PDF-1.4 contract")
    );

    let l = kh
        .run(&["contract", "list", "--client", "acme-gmbh"])
        .ok()
        .lines();
    assert_eq!(
        (l[0]["kind"].as_str(), l[0]["title"].as_str()),
        (Some("contract"), Some("NDA 2026"))
    );
    assert!(
        kh.run(&["contract", "list", "--client", "other"])
            .ok()
            .lines()
            .is_empty()
    );
    assert_eq!(
        kh.run(&["contract", "show", id]).ok().json()["end"],
        "2027-10-31"
    );

    assert_eq!(kh.run(&["contract", "rm", id]).code, 2);
    kh.run(&["contract", "rm", id, "--yes"]).ok();
    assert!(kh.gh.file(&format!("{base}.yaml")).is_none());
    assert!(kh.gh.file(&format!("{base}.pdf")).is_none());
    assert_eq!(kh.run(&["contract", "show", id]).code, 5);
}

#[test]
fn refusals() {
    let (kh, dir) = seed_local();
    let c1 = dir.join("c.yaml");
    let c1 = c1.to_str().unwrap();
    std::fs::write(c1, Y).unwrap();
    // unknown client, end before start, not a pdf file name
    assert_eq!(
        kh.run(&["contract", "save", "nobody", "--from", c1]).code,
        6
    );
    let c2 = dir.join("c2.yaml");
    let c2 = c2.to_str().unwrap();
    std::fs::write(c2, "title: T\nstart: 2026-11-01\nend: 2026-01-01\n").unwrap();
    assert_eq!(
        kh.run(&["contract", "save", "acme-gmbh", "--from", c2])
            .code,
        6
    );
    assert_eq!(kh.run(&["contract", "save", "acme-gmbh"]).code, 2);
    assert!(kh.run(&["contract", "list"]).ok().lines().is_empty());
}
