//! `kh travel` tests on the fake GitHub and on a local clone. Owner: B2.

use std::path::PathBuf;

use crate::harness::Kh;

const F: &str = "2026.travel.json";

/// A backend under test: `gh` = fake GitHub, else local clone.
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
}

fn each(f: impl Fn(&Env)) {
    for gh in [true, false] {
        f(&Env::new(gh));
    }
}

const SEED: &str = r#"{"version":1,"currency":"EUR","trips":[
 {"id":"now","title":"Rome","start":"2026-05-08","end":"2026-05-12","custom":[],"steps":[
   {"id":"s1","type":"flight","from":"A","to":"B","start":"","end":"","ref":"R","custom":[],"cost":50},
   {"id":"s2","type":"hotel","from":"a","to":"b","ref":"r","custom":[],"cost":100.5}]},
 {"id":"later","title":"Oslo","start":"2026-08-01","custom":[],"steps":[]},
 {"id":"none","title":"Undated","custom":[],"steps":[]}]}"#;

fn step_ids(env: &Env) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(&env.file(F).unwrap()).unwrap();
    v["trips"][0]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn list_show_next_cost() {
    each(|e| {
        e.put(F, SEED);
        let l = e.run(&["travel", "list", F]).ok().lines();
        let ids: Vec<_> = l.iter().map(|v| v["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["now", "later", "none"]);
        assert_eq!(
            (l[0]["kind"].as_str(), l[0]["steps"].as_u64()),
            (Some("trip"), Some(2))
        );
        assert_eq!(l[0]["cost"], 150.5);
        // no file argument: every *.travel.json
        assert_eq!(e.run(&["travel", "list"]).ok().lines().len(), 3);

        let s = e.run(&["travel", "show", F, "Rome"]).ok().json();
        assert_eq!(s["id"], "now");
        assert_eq!(s["steps"][1]["id"], "s2");
        assert_eq!(e.run(&["travel", "show", F, "zz"]).code, 5);

        assert_eq!(e.run(&["travel", "next", F]).ok().json()["id"], "now");
        let c = e.run(&["travel", "cost", F]).ok().json();
        assert_eq!(
            (c["total"].as_f64(), c["text"].as_str()),
            (Some(150.5), Some("150.50 EUR"))
        );
        assert_eq!(
            e.run(&["travel", "cost", F, "now"]).ok().json()["total"],
            150.5
        );
        assert_eq!(e.run(&["travel", "list", "x.md"]).code, 2);
        assert_eq!(e.run(&["travel", "list", "missing.travel.json"]).code, 5);
    });
}

#[test]
fn next_is_not_found_without_a_future_trip() {
    each(|e| {
        e.put(
            F,
            r#"{"trips":[{"id":"p","title":"P","start":"2026-01-01"}]}"#,
        );
        assert_eq!(e.run(&["travel", "next", F]).code, 5);
    });
}

#[test]
fn trip_add_update_rm() {
    each(|e| {
        let o = e
            .run(&[
                "travel",
                "trip",
                "add",
                F,
                "Paris",
                "--start",
                "2026-06-01",
                "--end",
                "2026-06-05",
                "--custom",
                "k=v",
            ])
            .ok()
            .json();
        assert_eq!(o["action"], "travel.trip.add");
        let id = o["id"].as_str().unwrap().to_string();
        let text = e.file(F).unwrap();
        assert!(
            text.ends_with('\n') && text.contains("\"title\": \"Paris\""),
            "{text}"
        );

        let o = e
            .run(&[
                "travel",
                "trip",
                "update",
                F,
                "paris",
                "--destination",
                "FR",
                "--unset-custom",
                "k",
            ])
            .ok()
            .json();
        assert_eq!(o["id"], id.as_str());
        let text = e.file(F).unwrap();
        assert!(
            text.contains("\"destination\": \"FR\"") && !text.contains("\"k\""),
            "{text}"
        );

        // invalid dates / order
        assert_eq!(
            e.run(&["travel", "trip", "update", F, &id, "--end", "2026-05-01"])
                .code,
            6
        );
        assert_eq!(
            e.run(&["travel", "trip", "add", F, "X", "--start", "2026-13-40"])
                .code,
            6
        );

        // rm needs --yes without a tty
        assert_eq!(e.run(&["travel", "trip", "rm", F, &id]).code, 2);
        e.run(&["--yes", "travel", "trip", "rm", F, &id]).ok();
        assert!(!e.file(F).unwrap().contains("Paris"));
        assert_eq!(
            e.run(&["travel", "trip", "update", F, "nope", "--title", "x"])
                .code,
            5
        );
    });
}

#[test]
fn step_add_update_rm() {
    each(|e| {
        e.put(F, SEED);
        let o = e
            .run(&[
                "travel",
                "step",
                "add",
                F,
                "now",
                "train",
                "--set",
                "from=X",
                "--set",
                "to=Y",
                "--cost",
                "12.5",
                "--set",
                "address=Via 1",
                "--custom",
                "Seat=1A",
            ])
            .ok()
            .json();
        assert_eq!(
            (o["action"].as_str(), o["type"].as_str()),
            (Some("travel.step.add"), Some("train"))
        );
        let sid = o["id"].as_str().unwrap().to_string();
        let s = e.run(&["travel", "show", F, "now"]).ok().json();
        let st = &s["steps"][2];
        assert_eq!(
            (st["from"].as_str(), st["cost"].as_f64()),
            (Some("X"), Some(12.5))
        );
        assert!(st["mapsLink"].as_str().unwrap().contains("Via%201"));

        e.run(&[
            "travel", "step", "update", F, "now", &sid, "--cost", "20", "--set", "ref=Z",
        ])
        .ok();
        let s = e.run(&["travel", "show", F, "now"]).ok().json();
        assert_eq!(
            (
                s["steps"][2]["cost"].as_f64(),
                s["steps"][2]["ref"].as_str()
            ),
            (Some(20.0), Some("Z"))
        );

        // invalid: key of another type, cost on general, unknown step/type
        assert_eq!(
            e.run(&[
                "travel", "step", "update", F, "now", &sid, "--set", "title=x"
            ])
            .code,
            2
        );
        assert_eq!(
            e.run(&["travel", "step", "add", F, "now", "general", "--cost", "3"])
                .code,
            2
        );
        assert_eq!(e.run(&["travel", "step", "add", F, "now", "boat"]).code, 2);
        assert_eq!(
            e.run(&["travel", "step", "update", F, "now", "nope", "--cost", "1"])
                .code,
            5
        );

        assert_eq!(e.run(&["travel", "step", "rm", F, "now", &sid]).code, 2);
        e.run(&["-y", "travel", "step", "rm", F, "now", &sid]).ok();
        assert_eq!(step_ids(e), ["s1", "s2"]);
    });
}

#[test]
fn step_move_swaps_neighbours() {
    each(|e| {
        e.put(F, SEED);
        let o = e
            .run(&["travel", "step", "move", F, "now", "s1", "down"])
            .ok()
            .json();
        assert_eq!(
            (o["action"].as_str(), o["position"].as_u64()),
            (Some("travel.step.move"), Some(2))
        );
        assert_eq!(step_ids(e), ["s2", "s1"]);
        e.run(&["travel", "step", "move", F, "now", "s1", "up"])
            .ok();
        assert_eq!(step_ids(e), ["s1", "s2"]);
        // at the edge: ok, order unchanged
        e.run(&["travel", "step", "move", F, "now", "s1", "up"])
            .ok();
        assert_eq!(step_ids(e), ["s1", "s2"]);
        assert_eq!(
            e.run(&["travel", "step", "move", F, "now", "s1", "sideways"])
                .code,
            2
        );
        assert_eq!(
            e.run(&["travel", "step", "move", F, "now", "zz", "up"])
                .code,
            5
        );
    });
}

#[test]
fn message_override_and_dry_run_and_unreadable() {
    let e = Env::new(true);
    e.put(F, SEED);
    e.run(&["--dry-run", "travel", "trip", "add", F, "Dry"])
        .ok();
    assert!(!e.file(F).unwrap().contains("Dry"));
    e.put("bad.travel.json", "{oops");
    assert_eq!(
        e.run(&["travel", "trip", "add", "bad.travel.json", "X"])
            .code,
        6
    );
    assert_eq!(e.file("bad.travel.json").unwrap(), "{oops");
    e.run(&["-m", "custom msg", "travel", "trip", "add", F, "Msg"])
        .ok();
}
