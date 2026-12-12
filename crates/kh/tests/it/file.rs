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
