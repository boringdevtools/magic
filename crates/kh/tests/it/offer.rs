//! `kh offer` tests. Owner: D1.

use crate::business::{B, seed_gh, seed_local};
use crate::harness::read;

#[test]
fn list_show_decide_on_github() {
    let kh = seed_gh();
    let l = kh.run(&["offer", "list"]).ok().lines();
    assert_eq!(l.len(), 1);
    assert_eq!(
        (
            l[0]["kind"].as_str(),
            l[0]["id"].as_str(),
            l[0]["status"].as_str()
        ),
        (Some("offer"), Some("AN-2026-001"), Some("expired"))
    );
    assert_eq!(l[0]["gross"], 119000);
    assert_eq!(
        kh.run(&["offer", "list", "--status", "accepted"])
            .ok()
            .lines()
            .len(),
        0
    );

    let s = kh.run(&["offer", "show", "AN-2026-001"]).ok().json();
    assert_eq!(s["offer"]["number"], "AN-2026-001");
    assert_eq!(s["status"], "expired");
    assert_eq!(kh.run(&["offer", "show", "AN-9"]).code, 5);

    let r = kh
        .run(&["offer", "decide", "AN-2026-001", "accepted"])
        .ok()
        .json();
    assert_eq!(r["action"], "offer.decide");
    let ev = kh.gh.file(&format!("{B}/events.jsonl")).unwrap();
    assert!(
        ev.contains("\"doc\":\"AN-2026-001\"") && ev.contains("\"type\":\"accepted\""),
        "{ev}"
    );
    assert_eq!(
        kh.run(&["offer", "list", "--status", "accepted"])
            .ok()
            .lines()
            .len(),
        1
    );
    // one decision per offer; unknown offer; unknown decision
    assert_eq!(
        kh.run(&["offer", "decide", "AN-2026-001", "declined"]).code,
        6
    );
    assert_eq!(kh.run(&["offer", "decide", "AN-9", "accepted"]).code, 5);
    assert_eq!(kh.run(&["offer", "decide", "AN-2026-001", "maybe"]).code, 2);
}

#[test]
fn accepting_activates_a_lead_and_convert_makes_one_draft_locally() {
    let (kh, dir) = seed_local();
    let client = dir.join(format!("{B}/clients/acme-gmbh/client.yaml"));
    std::fs::write(
        &client,
        read(&client).replace("stage: active", "stage: offer-sent"),
    )
    .unwrap();
    kh.run(&["offer", "decide", "AN-2026-001", "accepted"]).ok();
    assert!(read(&client).contains("stage: active"));

    let r = kh.run(&["offer", "convert", "AN-2026-001"]).ok().json();
    assert_eq!(r["action"], "offer.convert");
    let id = r["id"].as_str().unwrap();
    let d = read(&dir.join(format!("{B}/drafts/{id}.yaml")));
    assert!(
        d.contains("from_offer: AN-2026-001") && d.contains("kind: invoice"),
        "{d}"
    );
    assert_eq!(kh.run(&["offer", "convert", "AN-2026-001"]).code, 6);
    assert_eq!(kh.run(&["offer", "convert", "AN-9"]).code, 5);
}

#[test]
fn a_declined_offer_is_not_converted() {
    let (kh, _) = seed_local();
    kh.run(&["offer", "decide", "AN-2026-001", "declined"]).ok();
    assert_eq!(kh.run(&["offer", "convert", "AN-2026-001"]).code, 6);
}
