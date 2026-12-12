//! C1: `kh file` on the fake GitHub and on a temp clone.

use crate::harness::{Kh, REPO, read};

const COMMITS: &str = "/repos/me/notes/git/commits";
const CONFIG: &str = ".kh/.dashboard.config.json";

fn config_json() -> String {
    serde_json::json!({
        "version": 1,
        "theme": "dark",
        "dashboards": [{"id": "default", "name": "Main"}],
        "entries": [
            {"path": "a.md", "dashboard": "default"},
            {"path": "keep.md", "dashboard": "default"},
        ],
        "files": {"recentlyOpened": ["a.md", "keep.md"], "quickNotes": ["a.md"]},
    })
    .to_string()
}

fn config_of(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn mv_is_one_commit_and_fixes_the_dashboard() {
    let kh = Kh::new();
    kh.gh.put_file("a.md", "hello\n");
    kh.gh.put_file("keep.md", "k\n");
    kh.gh.put_file(CONFIG, &config_json());
    kh.gh.clear_log();
    let r = kh.run(&["file", "mv", "a.md", "dir/b.md", "--json"]).ok();
    let o = r.json();
    assert_eq!(
        (o["ok"].as_bool(), o["action"].as_str()),
        (Some(true), Some("file.mv"))
    );
    assert_eq!(kh.gh.count("POST", COMMITS), 1, "{:?}", kh.gh.requests());
    let files = kh.gh.files();
    assert!(!files.contains_key("a.md"));
    assert_eq!(files["dir/b.md"], "hello\n");
    let c = config_of(&files[CONFIG]);
    assert_eq!(c["entries"][0]["path"], "dir/b.md");
    assert_eq!(c["entries"][1]["path"], "keep.md");
    assert_eq!(c["files"]["recentlyOpened"][0], "dir/b.md");
    assert_eq!(c["files"]["quickNotes"][0], "dir/b.md");
    assert_eq!(c["theme"], "dark", "unknown keys survive");
    assert!(o["commit"].is_string());
}

#[test]
fn mv_refuses_missing_source_and_existing_target() {
    let kh = Kh::new();
    kh.gh.put_file("a.md", "1");
    kh.gh.put_file("b.md", "2");
    let r = kh.run(&["file", "mv", "nope.md", "c.md"]);
    assert_eq!(
        (r.code, r.error()["error"]["code"].as_str()),
        (5, Some("not_found"))
    );
    let r = kh.run(&["file", "mv", "a.md", "b.md"]);
    assert_eq!(r.code, 4, "{r:?}");
    assert_eq!(kh.gh.file("b.md").unwrap(), "2");
    assert_eq!(kh.gh.file("a.md").unwrap(), "1");
}

#[test]
fn mvdir_moves_every_file_in_one_commit() {
    let kh = Kh::new();
    kh.gh.put_file("old/a.md", "a");
    kh.gh.put_file("old/sub/b.md", "b");
    kh.gh.put_file("other.md", "o");
    kh.gh.clear_log();
    let o = kh.run(&["file", "mvdir", "old", "new"]).ok().json();
    assert_eq!(o["action"], "file.mvdir");
    assert_eq!(kh.gh.count("POST", COMMITS), 1);
    let files = kh.gh.files();
    assert_eq!(files["new/a.md"], "a");
    assert_eq!(files["new/sub/b.md"], "b");
    assert!(!files.keys().any(|p| p.starts_with("old/")));
    assert_eq!(kh.run(&["file", "mvdir", "nothing", "x"]).code, 5);
    assert_eq!(kh.run(&["file", "mvdir", "new", "new/inner"]).code, 2);
}

#[test]
fn rm_needs_yes_and_cleans_the_dashboard() {
    let kh = Kh::new();
    kh.gh.put_file("a.md", "x");
    kh.gh.put_file(CONFIG, &config_json());
    let r = kh.run(&["file", "rm", "a.md"]);
    assert_eq!(r.code, 2, "stdin is not a tty: {r:?}");
    assert!(kh.gh.file("a.md").is_some());
    kh.gh.clear_log();
    let o = kh.run(&["file", "rm", "a.md", "--yes"]).ok().json();
    assert_eq!(o["action"], "file.rm");
    assert_eq!(kh.gh.count("POST", COMMITS), 1);
    assert!(kh.gh.file("a.md").is_none());
    let c = config_of(&kh.gh.file(CONFIG).unwrap());
    assert_eq!(c["entries"].as_array().unwrap().len(), 1);
    assert_eq!(c["files"]["recentlyOpened"], serde_json::json!(["keep.md"]));
    assert_eq!(kh.run(&["file", "rm", "a.md", "--yes"]).code, 5);
}

#[test]
fn issued_business_files_are_frozen() {
    let kh = Kh::new();
    let issued = ".kh/business/invoices/2026/RE-2026-0001.yaml";
    kh.gh.put_file(issued, "number: RE-2026-0001\n");
    kh.gh
        .put_file(".kh/business/invoices/2026/RE-2026-0001.pdf", "pdf");
    kh.gh.put_file("free.md", "x");
    for args in [
        vec!["file", "rm", issued, "--yes"],
        vec!["file", "mv", issued, "x.yaml"],
        vec![
            "file",
            "mv",
            "free.md",
            ".kh/business/invoices/2026/RE-2026-0002.yaml",
        ],
        vec!["file", "mvdir", ".kh/business/invoices", "inv"],
        vec!["file", "put", issued, "--stdin"],
        vec![
            "file",
            "new",
            ".kh/business/invoices/2026/RE-2026-0003.yaml",
        ],
    ] {
        let r = kh.run(&args);
        assert_eq!(r.code, 6, "{args:?}: {r:?}");
        assert!(
            r.error()["error"]["message"]
                .as_str()
                .unwrap()
                .contains("credit note")
        );
    }
    assert!(kh.gh.file(issued).is_some());
    // a contract PDF is not frozen; a plain file next to issued ones moves freely
    assert_eq!(kh.run(&["file", "mv", "free.md", "free2.md"]).code, 0);
}

#[test]
fn new_writes_the_kind_template() {
    let kh = Kh::new();
    let o = kh.run(&["file", "new", "notes/work.todos.md"]).ok().json();
    assert_eq!(
        (o["action"].as_str(), o["path"].as_str()),
        (Some("file.new"), Some("notes/work.todos.md"))
    );
    assert_eq!(o["kind"], "todo");
    assert_eq!(kh.gh.file("notes/work.todos.md").unwrap(), "- [ ] New Task");
    // --kind appends the suffix
    let o = kh
        .run(&["file", "new", "run", "--kind", "habit"])
        .ok()
        .json();
    assert_eq!(o["path"], "run.habit.csv");
    assert_eq!(
        kh.gh.file("run.habit.csv").unwrap(),
        "id,title,frequency,target,history\n"
    );
    assert_eq!(kh.run(&["file", "new", "x", "--kind", "nope"]).code, 2);
    // never overwrites
    assert_eq!(kh.run(&["file", "new", "notes/work.todos.md"]).code, 4);
    assert_eq!(kh.gh.file("notes/work.todos.md").unwrap(), "- [ ] New Task");
}

#[test]
fn put_cat_list_url_and_kinds() {
    let kh = Kh::new();
    let r = kh
        .run_stdin(&["file", "put", "a.md", "--stdin"], Some("one\n"))
        .ok();
    let o = r.json();
    assert_eq!(o["action"], "file.put");
    assert_eq!(kh.gh.file("a.md").unwrap(), "one\n");
    let cat = kh.run(&["file", "cat", "a.md"]).ok();
    assert_eq!(cat.stdout, "one\n");
    let info = kh.run(&["file", "cat", "a.md", "--json"]).ok().json();
    assert_eq!(info["content"], "one\n");
    let sha = info["sha"].as_str().unwrap().to_string();
    // stale sha = conflict
    let r = kh.run_stdin(
        &["file", "put", "a.md", "--stdin", "--sha", "deadbeef"],
        Some("two\n"),
    );
    assert_eq!(r.code, 4, "{r:?}");
    kh.run_stdin(
        &["file", "put", "a.md", "--stdin", "--sha", &sha],
        Some("two\n"),
    )
    .ok();
    assert_eq!(kh.gh.file("a.md").unwrap(), "two\n");
    assert_eq!(kh.run(&["file", "cat", "missing.md"]).code, 5);

    kh.gh.put_file("x/b.todos.md", "- [ ] t");
    let l = kh.run(&["file", "list", "x"]).ok().lines();
    assert_eq!(l.len(), 1);
    assert_eq!(
        (l[0]["path"].as_str(), l[0]["kind"].as_str()),
        (Some("x/b.todos.md"), Some("todo"))
    );
    let l = kh.run(&["file", "list", "--kind", "todo"]).ok().lines();
    assert_eq!(l.len(), 1);
    let u = kh.run(&["file", "url", "a b.md"]).ok().json();
    assert_eq!(
        u["url"],
        format!(
            "https://app.kaihuman.com/files/a%20b.md?repo={}",
            REPO.replace('/', "%2F")
        )
    );
    let k = kh.run(&["file", "kinds"]).ok().lines();
    assert!(
        k.iter()
            .any(|v| v["kind"] == "todo" && v["suffix"] == ".todos.md")
    );
}

#[test]
fn local_clone_mv_and_dry_run() {
    let kh = Kh::new();
    let d = kh.local();
    std::fs::write(d.join("a.md"), "hi").unwrap();
    std::fs::write(d.join(".kh/.dashboard.config.json"), config_json()).unwrap();
    let dir = d.to_str().unwrap();
    let o = kh
        .run(&["--dir", dir, "--dry-run", "file", "mv", "a.md", "b.md"])
        .ok();
    assert!(o.stdout.contains("dry_run"), "{o:?}");
    assert!(d.join("a.md").exists());
    kh.run(&["--dir", dir, "file", "mv", "a.md", "b.md"]).ok();
    assert!(!d.join("a.md").exists());
    assert_eq!(read(&d.join("b.md")), "hi");
    let c = config_of(&read(&d.join(".kh/.dashboard.config.json")));
    assert_eq!(c["entries"][0]["path"], "b.md");
    assert_eq!(
        kh.gh.requests().len(),
        0,
        "no GitHub call for a local clone"
    );
}

#[test]
fn put_base_merges_lines_and_conflicts_with_exit_4() {
    let kh = Kh::new();
    kh.gh.put_file("n.md", "a\nB\nc\n"); // remote moved on from "a\nb\nc\n"
    std::fs::write(kh.home.path().join("base.md"), "a\nb\nc\n").unwrap();
    let r = kh
        .run_stdin(
            &["file", "put", "n.md", "--stdin", "--base", "base.md"],
            Some("A\nb\nc\n"),
        )
        .ok()
        .json();
    assert_eq!(r["merged"], true);
    assert_eq!(kh.gh.file("n.md").unwrap(), "A\nB\nc\n");
    let r = kh.run_stdin(
        &["file", "put", "n.md", "--stdin", "--base", "base.md"],
        Some("a\nX\nc\n"),
    );
    assert_eq!(r.code, 4, "{r:?}");
}

#[test]
fn put_base_uses_the_read_later_merger() {
    let kh = Kh::new();
    // canonical text: the console's field order, pretty JSON
    let ser = |ids: &[&str]| {
        let items: Vec<String> = ids
            .iter()
            .map(|i| {
                format!(
                    "    {{\n      \"id\": \"{i}\",\n      \"url\": \"https://e.com/{i}\",\n      \"status\": \"new\"\n    }}"
                )
            })
            .collect();
        format!("{{\n  \"items\": [\n{}\n  ]\n}}", items.join(",\n"))
    };
    kh.gh.put_file("l.readitlater.json", &ser(&["1", "R"]));
    std::fs::write(kh.home.path().join("base.json"), ser(&["1"])).unwrap();
    kh.run_stdin(
        &[
            "file",
            "put",
            "l.readitlater.json",
            "--stdin",
            "--base",
            "base.json",
        ],
        Some(&ser(&["1", "L"])),
    )
    .ok();
    let got: serde_json::Value =
        serde_json::from_str(&kh.gh.file("l.readitlater.json").unwrap()).unwrap();
    let ids: Vec<_> = got["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["1", "R", "L"]);
}

#[test]
fn enc_files_need_the_passphrase() {
    let mut kh = Kh::new();
    // no passphrase: exit 3, nothing written
    let r = kh.run_stdin(&["file", "put", "s.md.enc", "--stdin"], Some("secret\n"));
    assert_eq!(r.code, 3, "{r:?}");
    assert!(kh.gh.file("s.md.enc").is_none());
    kh.set("KH_PASSPHRASE", "pw");
    kh.run_stdin(&["file", "put", "s.md.enc", "--stdin"], Some("secret\n"))
        .ok();
    let stored = kh.gh.file("s.md.enc").unwrap();
    assert!(!stored.contains("secret"));
    assert_eq!(kh.run(&["file", "cat", "s.md.enc"]).ok().stdout, "secret\n");
    assert_eq!(
        kh.run(&["file", "cat", "s.md.enc", "--raw"]).ok().stdout,
        stored
    );
    let mut bad = Kh::new();
    bad.gh.put_file("s.md.enc", &stored);
    bad.set("KH_PASSPHRASE", "nope");
    assert_eq!(bad.run(&["file", "cat", "s.md.enc"]).code, 3);
    let none = Kh::new();
    none.gh.put_file("s.md.enc", &stored);
    assert_eq!(none.run(&["file", "cat", "s.md.enc"]).code, 3);
    // merge on plaintext
    std::fs::write(kh.home.path().join("b.txt"), "a\nb\n").unwrap();
    kh.run_stdin(&["file", "put", "s.md.enc", "--stdin"], Some("a\nB\n"))
        .ok();
    kh.run_stdin(
        &["file", "put", "s.md.enc", "--stdin", "--base", "b.txt"],
        Some("A\nb\n"),
    )
    .ok();
    assert_eq!(kh.run(&["file", "cat", "s.md.enc"]).ok().stdout, "A\nB\n");
}

#[test]
fn enc_base_with_raw_and_mv_across_enc_are_usage_errors() {
    let mut kh = Kh::new();
    kh.set("KH_PASSPHRASE", "pw");
    kh.gh.put_file("a.md", "x\n");
    kh.gh.put_file("d/s.enc", "x\n");
    std::fs::write(kh.home.path().join("b.txt"), "a\n").unwrap();
    let r = kh.run_stdin(
        &[
            "file", "put", "s.enc", "--stdin", "--raw", "--base", "b.txt",
        ],
        Some("a\n"),
    );
    assert_eq!(r.code, 2, "{r:?}");
    assert_eq!(kh.run(&["file", "mv", "a.md", "a.md.enc"]).code, 2);
    assert!(kh.gh.file("a.md").is_some());
}
