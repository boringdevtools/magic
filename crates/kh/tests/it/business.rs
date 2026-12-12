//! `kh business` tests, and the business fixture the other D1 test files seed. Owner: D1.

use std::path::Path;

use crate::harness::{Kh, read};

pub const B: &str = ".kh/business";
pub const CLIENT_PATH: &str = ".kh/business/clients/acme-gmbh/client.yaml";
pub const NOW: &str = "2026-11-10T09:00:00Z";

pub const PROFILE: &str = "name: Jana Beispiel
address:
  street: Musterweg 1
  postcode: \"10115\"
  city: Berlin
  country: DE
vat_id: DE123456789
contact:
  name: Jana Beispiel
  email: jana@example.com
bank:
  iban: DE89370400440532013000
jurisdiction: de
vat_regime: regular
currency: EUR
language: de
payment_terms_days: 14
default_vat_rate: \"19\"
";

const CLIENT: &str = "name: Acme GmbH
address:
  street: Hauptstrasse 5
  postcode: \"80331\"
  city: Muenchen
  country: DE
payment_terms_days: 14
stage: active
";

const PROJECT: &str = "client: acme-gmbh
name: Website relaunch
status: active
rate:
  per: hour
  amount: 9500
";

const DRAFT: &str = "id: 01M5KA3Q00W16BGNTZ49EKRX27
kind: invoice
client: acme-gmbh
project: website
service_period:
  start: 2026-10-01
  end: 2026-10-31
lines:
  - description: Development
    quantity: \"7.5\"
    unit: HUR
    unit_price: 9500
    vat_category: S
    vat_rate: \"19\"
";

const PARTIES: &str = "seller:
  name: Jana Beispiel
  address:
    street: Musterweg 1
    postcode: \"10115\"
    city: Berlin
    country: DE
  vat_id: DE123456789
buyer:
  name: Acme GmbH
  address:
    street: Hauptstrasse 5
    postcode: \"80331\"
    city: Muenchen
    country: DE
";

fn invoice() -> String {
    format!(
        "number: RE-2026-0001
draft_id: 01M5KA3Q00W16BGNTZ49EKRX00
type_code: 380
issue_date: 2026-10-26
due_date: 2026-11-09
jurisdiction: de
kind: invoice
client: acme-gmbh
project: website
lines:
  - description: Development
    quantity: \"7.5\"
    unit: HUR
    unit_price: 9500
    vat_category: S
    vat_rate: \"19\"
{PARTIES}payment:
  means_code: \"58\"
  iban: DE89370400440532013000
  reference: RE-2026-0001
totals:
  net: 71250
  vat: 13538
  gross: 84788
  breakdown:
    - category: S
      rate: \"19\"
      taxable: 71250
      tax: 13538
legal_notes: []
retain_until: 2034-12-31
"
    )
}

fn offer() -> String {
    format!(
        "number: AN-2026-001
draft_id: 01M5KA3Q00W16BGNTZ49EKRX01
type_code: null
issue_date: 2026-09-01
jurisdiction: de
kind: offer
client: acme-gmbh
valid_until: 2026-09-30
lines:
  - description: Concept
    quantity: \"2\"
    unit: C62
    unit_price: 50000
    vat_category: S
    vat_rate: \"19\"
{PARTIES}totals:
  net: 100000
  vat: 19000
  gross: 119000
  breakdown:
    - category: S
      rate: \"19\"
      taxable: 100000
      tax: 19000
legal_notes: []
retain_until: 2034-12-31
"
    )
}

/// The business fixture (the `fixture_repo()` of palette-kaihuman, without contract and expense).
pub fn files() -> Vec<(String, String)> {
    let f = |p: &str, c: String| (format!("{B}/{p}"), c);
    vec![
        f("business.yaml", PROFILE.into()),
        f("clients/acme-gmbh/client.yaml", CLIENT.into()),
        f("clients/acme-gmbh/projects/website.yaml", PROJECT.into()),
        f("drafts/01M5KA3Q00W16BGNTZ49EKRX27.yaml", DRAFT.into()),
        f("invoices/2026/RE-2026-0001.yaml", invoice()),
        f("offers/2026/AN-2026-001.yaml", offer()),
        f(
            "time/2026-10.jsonl",
            "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWD01\",\"date\":\"2026-10-20\",\"minutes\":450,\"client\":\"acme-gmbh\",\"project\":\"website\",\"note\":\"Implementation\",\"invoice\":\"RE-2026-0001\"}\n".into(),
        ),
        f(
            "payments/2026.jsonl",
            "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWD02\",\"date\":\"2026-11-05\",\"invoice\":\"RE-2026-0001\",\"amount\":84788,\"method\":\"bank\"}\n".into(),
        ),
        f(
            "events.jsonl",
            "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWD03\",\"at\":\"2026-10-26T10:00:00Z\",\"doc\":\"RE-2026-0001\",\"type\":\"sent\"}\n".into(),
        ),
    ]
}

/// The fixture on the fake GitHub, `KH_NOW` fixed.
pub fn seed_gh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    for (p, c) in files() {
        kh.gh.put_file(&p, &c);
    }
    kh
}

/// The fixture in a local clone, `KH_DIR` set; returns the clone.
pub fn seed_local() -> (Kh, std::path::PathBuf) {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    for (p, c) in files() {
        let f = dir.join(&p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, c).unwrap();
    }
    (kh, dir)
}

fn commits(kh: &Kh) -> usize {
    kh.gh.count("POST", "/repos/me/notes/git/commits")
        + kh.gh.count("PUT", "/repos/me/notes/contents")
}

#[test]
fn status_attention_and_reminders_on_github() {
    let kh = seed_gh();
    let s = kh.run(&["business", "status"]).ok().json();
    assert_eq!(s["currency"], "EUR");
    assert_eq!(s["open_total"], 0);
    assert_eq!(s["drafts"].as_array().unwrap().len(), 1);
    assert_eq!(s["pipeline"]["active"], 1);
    assert_eq!(s["vat"]["quarter"]["period"], "2026-Q4");
    assert_eq!(s["vat"]["quarter"]["applicable"], true);

    // the draft is the next step; no overdue invoice while the payment is in
    let a = kh.run(&["business", "attention"]).ok().lines();
    assert_eq!(a.len(), 1, "{a:?}");
    assert_eq!(a[0]["kind"], "attention");
    assert_eq!(a[0]["id"], "draft:01M5KA3Q00W16BGNTZ49EKRX27");
    assert_eq!(a[0]["tone"], "todo");

    kh.gh.remove_file(&format!("{B}/payments/2026.jsonl"));
    let a = kh.run(&["business", "attention"]).ok().lines();
    assert_eq!(a[0]["id"], "overdue:RE-2026-0001");
    assert_eq!(a[0]["tone"], "warning");
    assert!(
        a[0]["command"]
            .as_str()
            .unwrap()
            .contains("kh payment add RE-2026-0001")
    );
    let s = kh.run(&["business", "status"]).ok().json();
    assert_eq!(
        (s["open_total"].as_i64(), s["overdue_total"].as_i64()),
        (Some(84788), Some(84788))
    );

    // nothing due within the windows
    assert!(kh.run(&["business", "reminders"]).ok().lines().is_empty());
}

#[test]
fn reminders_list_retainers_and_contracts_locally() {
    let (kh, dir) = seed_local();
    std::fs::write(
        dir.join(format!("{B}/clients/acme-gmbh/projects/care.yaml")),
        "client: acme-gmbh\nname: Care\nstatus: active\nretainer:\n  amount: 50000\n  interval: monthly\n  next_date: 2026-11-15\n  description: Care\n",
    )
    .unwrap();
    let r = kh.run(&["business", "reminders"]).ok().lines();
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(
        (r[0]["kind"].as_str(), r[0]["date"].as_str()),
        (Some("retainer"), Some("2026-11-15"))
    );
    assert_eq!(r[0]["id"], "acme-gmbh/care");
    assert_eq!(r[0]["has_draft"], false);
}

#[test]
fn profile_show_and_print_set_keep_the_rest() {
    let (kh, dir) = seed_local();
    let p = kh.run(&["business", "profile", "show"]).ok().json();
    assert_eq!(p["profile"]["name"], "Jana Beispiel");

    let r = kh
        .run(&[
            "business",
            "profile",
            "print-set",
            "paper=Letter",
            "accent=#336699",
        ])
        .ok()
        .json();
    assert_eq!(r["action"], "business.profile.print-set");
    let y = read(&dir.join(format!("{B}/business.yaml")));
    assert!(y.starts_with(PROFILE.trim_end_matches('\n')), "{y}");
    assert!(y.contains("print:") && y.contains("paper: Letter"), "{y}");

    // invalid value: exit 6, file unchanged; unknown key: usage
    let before = y;
    assert_eq!(
        kh.run(&["business", "profile", "print-set", "paper=A3"])
            .code,
        6
    );
    assert_eq!(
        kh.run(&["business", "profile", "print-set", "colour=red"])
            .code,
        2
    );
    assert_eq!(read(&dir.join(format!("{B}/business.yaml"))), before);
}

#[test]
fn enable_writes_the_scaffold_once_on_github() {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    kh.gh.put_file("README.md", "notes\n");
    let from = kh.home.path().join("profile.yaml");
    std::fs::write(&from, PROFILE).unwrap();
    let from = from.to_str().unwrap();

    // not enabled yet: every business command says so
    assert_eq!(kh.run(&["client", "list"]).code, 5);
    // destructive: needs --yes
    assert_eq!(kh.run(&["business", "enable", "--from", from]).code, 2);
    assert!(kh.gh.file(&format!("{B}/business.yaml")).is_none());

    let before = commits(&kh);
    let r = kh
        .run(&["business", "enable", "--from", from, "--yes"])
        .ok()
        .json();
    assert_eq!(r["action"], "business.enable");
    assert_eq!(commits(&kh), before + 1);
    // the validated profile, in the writer's key order
    let y = kh.gh.file(&format!("{B}/business.yaml")).unwrap();
    assert!(
        y.starts_with("name: Jana Beispiel\n") && y.contains("iban: DE89370400440532013000"),
        "{y}"
    );
    for p in [
        "events.jsonl",
        "links.jsonl",
        "clients/.gitkeep",
        "invoices/.gitkeep",
    ] {
        assert_eq!(kh.gh.file(&format!("{B}/{p}")).as_deref(), Some(""), "{p}");
    }
    assert!(kh.run(&["client", "list"]).ok().lines().is_empty());
    assert_eq!(
        kh.run(&["business", "enable", "--from", from, "--yes"])
            .code,
        6
    );
}

#[test]
fn enable_refuses_an_invalid_profile_and_a_public_repo() {
    let (kh, dir) = seed_local();
    std::fs::remove_dir_all(dir.join(B)).unwrap();
    let bad = kh.home.path().join("bad.yaml");
    std::fs::write(&bad, "name: X\n").unwrap();
    let r = kh.run(&[
        "business",
        "enable",
        "--from",
        bad.to_str().unwrap(),
        "--yes",
    ]);
    assert_eq!(r.code, 6, "{r:?}");
    assert!(!Path::new(&dir.join(format!("{B}/business.yaml"))).exists());

    let good = kh.home.path().join("good.yaml");
    std::fs::write(&good, PROFILE).unwrap();
    kh.run(&[
        "business",
        "enable",
        "--from",
        good.to_str().unwrap(),
        "--yes",
    ])
    .ok();
    assert!(dir.join(format!("{B}/business.yaml")).exists());

    let mut gh = Kh::new();
    gh.gh.canned(
        "/repos/me/notes",
        200,
        r#"{"full_name":"me/notes","private":false,"default_branch":"main"}"#,
    );
    gh.set("KH_NOW", NOW);
    gh.gh.put_file("README.md", "notes\n");
    let r = gh.run(&[
        "business",
        "enable",
        "--from",
        good.to_str().unwrap(),
        "--yes",
    ]);
    assert_eq!(r.code, 6, "{r:?}");
    assert!(
        r.error()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("private")
    );
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let p = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &p);
        } else {
            std::fs::copy(e.path(), p).unwrap();
        }
    }
}

#[test]
fn check_is_clean_then_fails_on_an_edited_issued_file_against_a_base_dir() {
    let (kh, dir) = seed_local();
    let r = kh.run(&["business", "check"]).ok();
    let sum = r.lines().pop().unwrap();
    assert_eq!(
        (
            sum["kind"].as_str(),
            sum["errors"].clone(),
            sum["no_base"].clone()
        ),
        (Some("summary"), 0.into(), true.into())
    );

    let base = kh.home.path().join("base");
    copy_dir(&dir.join(".kh"), &base.join(".kh"));
    let base = base.to_str().unwrap();
    kh.run(&["business", "check", "--base", base]).ok();

    let inv = dir.join(format!("{B}/invoices/2026/RE-2026-0001.yaml"));
    std::fs::write(&inv, read(&inv).replace("Development", "Dev")).unwrap();
    let r = kh.run(&["business", "check", "--base", base]);
    assert_eq!(r.code, 6, "{r:?}");
    let f = r.lines();
    assert!(
        f.iter().any(|x| x["level"] == "error"
            && x["path"] == format!("{B}/invoices/2026/RE-2026-0001.yaml")),
        "{f:?}"
    );
    // annotations for CI
    let a = kh.run(&["business", "check", "--base", base, "--annotate"]);
    assert_eq!(a.code, 6);
    assert!(a.stdout.starts_with("::error file="), "{}", a.stdout);
    // without a base the edit alone is not a frozen-file change
    kh.run(&["business", "check"]).ok();
}

#[test]
fn check_against_a_git_revision() {
    let (kh, dir) = seed_local();
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    };
    std::fs::remove_dir_all(dir.join(".git")).unwrap();
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    kh.run(&["business", "check", "--base", "HEAD"]).ok();
    let inv = dir.join(format!("{B}/invoices/2026/RE-2026-0001.yaml"));
    std::fs::write(&inv, read(&inv).replace("Development", "Dev")).unwrap();
    assert_eq!(kh.run(&["business", "check", "--base", "HEAD"]).code, 6);
    // unknown revision and all-zero sha: no base, warning, exit 0
    let r = kh.run(&["business", "check", "--base", "nope"]).ok();
    assert_eq!(r.lines().pop().unwrap()["no_base"], true);
    kh.run(&["business", "check", "--base", &"0".repeat(40)])
        .ok();
    assert_eq!(kh.run(&["business", "check", "--base", "--x"]).code, 2);
}

#[test]
fn check_finds_a_broken_reference_on_github() {
    let kh = seed_gh();
    kh.run(&["business", "check"]).ok();
    kh.gh.put_file(
        &format!("{B}/payments/2026.jsonl"),
        "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWD02\",\"date\":\"2026-11-05\",\"invoice\":\"RE-2026-0099\",\"amount\":1}\n",
    );
    let r = kh.run(&["business", "check"]);
    assert_eq!(r.code, 6, "{r:?}");
    assert!(r.stdout.contains("RE-2026-0099"));
}

#[test]
fn csv_and_export() {
    let (kh, dir) = seed_local();
    let r = kh
        .run(&["business", "csv", "invoices", "--year", "2026"])
        .ok();
    assert!(
        r.stdout.starts_with('\u{feff}') && r.stdout.contains("RE-2026-0001;Rechnung;2026-10-26"),
        "{}",
        r.stdout
    );
    assert!(
        kh.run(&["business", "csv", "payments"])
            .ok()
            .stdout
            .contains("RE-2026-0001;847,88;bank")
    );
    assert!(
        kh.run(&["business", "csv", "expenses"])
            .ok()
            .stdout
            .lines()
            .count()
            == 1
    );
    assert!(
        kh.run(&["business", "csv", "vat"])
            .ok()
            .stdout
            .contains("2026-Q4")
    );
    assert_eq!(kh.run(&["business", "csv", "tax"]).code, 2);

    let zip = kh.home.path().join("e.zip");
    let r = kh
        .run(&["business", "export", "2026", "-o", zip.to_str().unwrap()])
        .ok()
        .json();
    assert_eq!(r["action"], "business.export");
    let bytes = std::fs::read(&zip).unwrap();
    assert!(bytes.starts_with(b"PK"));
    let text = String::from_utf8_lossy(&bytes);
    for n in [
        "invoices/2026/RE-2026-0001.yaml",
        "summary/invoices.csv",
        "SHA256SUMS",
        "business.yaml",
    ] {
        assert!(text.contains(n), "{n}");
    }
    assert_eq!(kh.run(&["business", "export", "26", "-o", "x.zip"]).code, 2);
    // existing file: refused without --yes; --dry-run writes nothing
    assert_eq!(
        kh.run(&["business", "export", "2026", "-o", zip.to_str().unwrap()])
            .code,
        2
    );
    let fresh = kh.home.path().join("dry.zip");
    let d = kh
        .run(&[
            "--dry-run",
            "business",
            "export",
            "2026",
            "-o",
            fresh.to_str().unwrap(),
        ])
        .ok()
        .json();
    assert_eq!(d["dry_run"], true);
    assert!(!fresh.exists());
    kh.run(&[
        "--yes",
        "business",
        "export",
        "2026",
        "-o",
        zip.to_str().unwrap(),
    ])
    .ok();
    assert!(dir.join(B).exists());
}
