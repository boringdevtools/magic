//! `kh expense` tests. Owner: D2.

use crate::business::{B, seed_gh, seed_local};

const Y: &str = "date: 2026-11-02\nsupplier: Bahn\ndescription: Ticket\ncategory: travel\nnet: 93.46\nvat_rate: \"7\"\nclient: acme-gmbh\n";

#[test]
fn save_with_receipt_is_one_commit_on_github() {
    let kh = seed_gh();
    let rec = kh.home.path().join("r.pdf");
    std::fs::write(&rec, b"%PDF-1.4 receipt").unwrap();
    let f = kh.home.path().join("e.yaml");
    std::fs::write(&f, Y).unwrap();
    let before = kh.gh.count("POST", "/repos/me/notes/git/commits");
    let r = kh
        .run(&[
            "expense",
            "save",
            "--from",
            f.to_str().unwrap(),
            "--receipt",
            rec.to_str().unwrap(),
        ])
        .ok()
        .json();
    let id = r["id"].as_str().unwrap();
    assert_eq!(r["gross"], 10000);
    assert_eq!(
        kh.gh.count("POST", "/repos/me/notes/git/commits"),
        before + 1
    );
    let y = kh.gh.file(&format!("{B}/expenses/2026/{id}.yaml")).unwrap();
    assert!(
        y.contains("vat: 654") && y.contains(&format!("receipt: {id}.pdf")),
        "{y}"
    );
    assert_eq!(
        kh.gh
            .file(&format!("{B}/expenses/2026/{id}.pdf"))
            .as_deref(),
        Some("%PDF-1.4 receipt")
    );

    let l = kh.run(&["expense", "list", "--year", "2026"]).ok().lines();
    assert_eq!(
        (l[0]["kind"].as_str(), l[0]["supplier"].as_str()),
        (Some("expense"), Some("Bahn"))
    );
    assert!(
        kh.run(&["expense", "list", "--year", "2025"])
            .ok()
            .lines()
            .is_empty()
    );
    assert_eq!(kh.run(&["expense", "show", id]).ok().json()["gross"], 10000);

    // rm: needs --yes, removes receipt too
    assert_eq!(kh.run(&["expense", "rm", id]).code, 2);
    kh.run(&["expense", "rm", id, "--yes"]).ok();
    assert!(kh.gh.file(&format!("{B}/expenses/2026/{id}.pdf")).is_none());
    assert!(
        kh.gh
            .file(&format!("{B}/expenses/2026/{id}.yaml"))
            .is_none()
    );
}

#[test]
fn validation_and_edit_keeps_the_receipt() {
    let (kh, dir) = seed_local();
    let bad = kh.run_stdin(
        &["expense", "save", "--stdin"],
        Some("supplier: X\nnet: abc\n"),
    );
    assert_eq!(bad.code, 6, "{bad:?}");
    let rec = dir.join("r.txt");
    std::fs::write(&rec, "x").unwrap();
    let f = dir.join("e.yaml");
    std::fs::write(&f, Y).unwrap();
    // wrong receipt type: nothing written
    assert_eq!(
        kh.run(&[
            "expense",
            "save",
            "--from",
            f.to_str().unwrap(),
            "--receipt",
            rec.to_str().unwrap()
        ])
        .code,
        6
    );
    assert!(!dir.join(format!("{B}/expenses")).exists());

    std::fs::write(dir.join("r.png"), b"png").unwrap();
    let id = kh
        .run(&[
            "expense",
            "save",
            "--from",
            f.to_str().unwrap(),
            "--receipt",
            dir.join("r.png").to_str().unwrap(),
        ])
        .ok()
        .json()["id"]
        .as_str()
        .unwrap()
        .to_string();
    // edit without a receipt: the stored one stays
    std::fs::write(&f, format!("id: {id}\n{Y}").replace("Ticket", "Ticket 2")).unwrap();
    kh.run(&["expense", "save", "--from", f.to_str().unwrap()])
        .ok();
    assert!(dir.join(format!("{B}/expenses/2026/{id}.png")).exists());
    assert!(
        crate::harness::read(&dir.join(format!("{B}/expenses/2026/{id}.yaml")))
            .contains("Ticket 2")
    );
}
