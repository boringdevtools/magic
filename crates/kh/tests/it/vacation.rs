//! `kh vacation` tests on the fake GitHub and on a local clone. Owner: B2.

use std::path::PathBuf;

use crate::harness::Kh;

const F: &str = "summer.vacation.json";

struct Env {
    kh: Kh,
    dir: Option<PathBuf>,
}

impl Env {
    fn new(gh: bool) -> Self {
        let mut kh = Kh::new();
        kh.set("KH_NOW", "2026-05-10T12:00:00+00:00[UTC]");
        let dir = (!gh).then(|| kh.local());
        Env { kh, dir }
    }
    fn put(&self, path: &str, text: &str) {
        match &self.dir {
            Some(d) => std::fs::write(d.join(path), text).unwrap(),
            None => {
                self.kh.gh.put_file(path, text);
            }
        }
    }
    fn file(&self, path: &str) -> Option<String> {
        match &self.dir {
            Some(d) => std::fs::read_to_string(d.join(path)).ok(),
            None => self.kh.gh.file(path),
        }
    }
    fn run(&self, args: &[&str]) -> crate::harness::Run {
        let mut a: Vec<String> = vec![];
        if let Some(d) = &self.dir {
            a.push("--dir".into());
            a.push(d.display().to_string());
        }
        a.extend(args.iter().map(|s| s.to_string()));
        let r: Vec<&str> = a.iter().map(String::as_str).collect();
        self.kh.run(&r)
    }
    fn names(&self, extra: &[&str]) -> Vec<String> {
        let mut a = vec!["vacation", "list", F];
        a.extend(extra);
        self.run(&a)
            .ok()
            .lines()
            .iter()
            .map(|v| v["name"].as_str().unwrap().to_string())
            .collect()
    }
}

fn each(f: impl Fn(&Env)) {
    for gh in [true, false] {
        f(&Env::new(gh));
    }
}

const SEED: &str = r#"{"version":1,"title":"Summer","currency":"EUR","custom":[],"destinations":[
 {"id":"a","name":"Bali","status":"idea","custom":[],"price":300,"rating":3},
 {"id":"b","name":"Aruba","status":"dropped","custom":[],"price":100},
 {"id":"c","name":"Cuba","status":"idea","custom":[],"rating":5}]}"#;

#[test]
fn list_filters_and_sorts() {
    each(|e| {
        e.put(F, SEED);
        let l = e.run(&["vacation", "list", F]).ok().lines();
        assert_eq!(
            (
                l[0]["kind"].as_str(),
                l[0]["id"].as_str(),
                l[2]["n"].as_u64()
            ),
            (Some("destination"), Some("a"), Some(3))
        );
        assert_eq!(e.names(&["--status", "idea"]), ["Bali", "Cuba"]);
        assert_eq!(e.names(&["--sort", "price"]), ["Aruba", "Bali", "Cuba"]);
        assert_eq!(e.names(&["--sort", "rating"]), ["Cuba", "Bali", "Aruba"]);
        assert_eq!(e.names(&["--sort", "name"]), ["Aruba", "Bali", "Cuba"]);
        assert_eq!(e.run(&["vacation", "list", F, "--status", "weird"]).code, 2);
        let s = e.run(&["vacation", "show", F]).ok().json();
        assert_eq!(
            (s["title"].as_str(), s["priceTotal"].as_f64()),
            (Some("Summer"), Some(300.0))
        );
        assert_eq!(e.run(&["vacation", "list", "nope.vacation.json"]).code, 5);
        assert_eq!(e.run(&["vacation", "list", "a.md"]).code, 2);
    });
}

#[test]
fn add_creates_file_and_update_rm_move() {
    each(|e| {
        let o = e
            .run(&[
                "vacation",
                "add",
                F,
                "Rome",
                "--status",
                "shortlist",
                "--rating",
                "4",
                "--price",
                "900",
                "--address",
                "a b",
            ])
            .ok()
            .json();
        assert_eq!(o["action"], "vacation.add");
        let id = o["id"].as_str().unwrap().to_string();
        let text = e.file(F).unwrap();
        assert!(
            text.contains("\"title\": \"Vacation\"") && text.contains("\"price\": 900"),
            "{text}"
        );
        assert!(!text.ends_with('\n'));

        e.run(&["vacation", "add", F, "Oslo"]).ok();
        e.run(&["vacation", "add", F, "Nice"]).ok();
        assert_eq!(e.names(&[]), ["Rome", "Oslo", "Nice"]);

        let o = e.run(&["vacation", "move", F, "Nice", "-2"]).ok().json();
        assert_eq!(o["position"], 1);
        assert_eq!(e.names(&[]), ["Nice", "Rome", "Oslo"]);
        e.run(&["vacation", "move", F, &id, "9"]).ok();
        assert_eq!(e.names(&[]), ["Nice", "Oslo", "Rome"]);

        e.run(&[
            "vacation", "update", F, "oslo", "--status", "booked", "--rating", "5", "--name",
            "Oslo2",
        ])
        .ok();
        let l = e
            .run(&["vacation", "list", F, "--status", "booked"])
            .ok()
            .lines();
        assert_eq!(
            (l[0]["name"].as_str(), l[0]["rating"].as_u64()),
            (Some("Oslo2"), Some(5))
        );
        e.run(&["vacation", "update", F, "Oslo2", "--clear-rating"])
            .ok();
        assert!(
            e.run(&["vacation", "list", F, "--status", "booked"])
                .ok()
                .lines()[0]
                .get("rating")
                .is_none()
        );

        assert_eq!(e.run(&["vacation", "add", F, "X", "--rating", "9"]).code, 6);
        assert_eq!(e.run(&["vacation", "add", F, "X", "--price=-1"]).code, 6);
        assert_eq!(
            e.run(&["vacation", "update", F, "nope", "--notes", "n"])
                .code,
            5
        );

        assert_eq!(e.run(&["vacation", "rm", F, "Nice"]).code, 2);
        e.run(&["--yes", "vacation", "rm", F, "Nice"]).ok();
        assert_eq!(e.names(&[]), ["Oslo2", "Rome"]);
    });
}

#[test]
fn unreadable_file_is_not_overwritten() {
    let e = Env::new(true);
    e.put(F, "{oops");
    assert_eq!(e.run(&["vacation", "add", F, "X"]).code, 6);
    assert_eq!(e.file(F).unwrap(), "{oops");
}

#[test]
fn non_object_json_is_not_overwritten() {
    let e = Env::new(true);
    e.put(F, "[1]");
    assert_eq!(e.run(&["vacation", "add", F, "X"]).code, 6);
    assert_eq!(e.file(F).unwrap(), "[1]");
}
