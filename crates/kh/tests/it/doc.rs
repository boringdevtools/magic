//! `kh doc` tests. Owner: D2.

use crate::business::{B, seed_local};
use crate::harness::read;

#[test]
fn new_check_and_list() {
    let (kh, dir) = seed_local();
    assert!(kh.run(&["doc", "list"]).ok().lines().is_empty());
    let r = kh
        .run(&[
            "doc",
            "new",
            "cover",
            "--template",
            "invoice",
            "--client",
            "acme-gmbh",
        ])
        .ok()
        .json();
    assert_eq!(r["path"], format!("{B}/documents/cover.md"));
    assert!(read(&dir.join(format!("{B}/documents/cover.md"))).contains("template: invoice"));
    // never overwrites
    assert_eq!(kh.run(&["doc", "new", "cover"]).code, 2);
    assert_eq!(kh.run(&["doc", "new", "x", "--template", "memo"]).code, 2);
    let l = kh.run(&["doc", "list"]).ok().lines();
    assert_eq!(
        (l[0]["kind"].as_str(), l[0]["id"].as_str()),
        (Some("document"), Some("cover"))
    );

    let c = kh.run(&["doc", "check", "cover"]).ok().json();
    assert_eq!(
        (
            c["ok"].clone(),
            c["template"].as_str(),
            c["client"].as_str()
        ),
        (true.into(), Some("invoice"), Some("Acme GmbH"))
    );
    // no client set: invalid
    kh.run(&["doc", "new", "blank"]).ok();
    assert_eq!(kh.run(&["doc", "check", "blank"]).code, 6);
    assert_eq!(kh.run(&["doc", "check", "nope"]).code, 5);
}
