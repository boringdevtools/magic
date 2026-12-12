//! `kh dash` tests. Owner: B2.

use crate::harness::{Kh, read};

const CFG: &str = r#"{"version":1,"theme":"amethyst","files":{"recentlyOpened":[".kh/b.todos.md",".kh/a.todos.md"]},"dashboards":[{"id":"main","name":"Main"},{"id":"fin","name":"Finance"}],"entries":[{"path":".kh/a.todos.md","dashboard":"main"},{"path":".kh/b.todos.md","dashboard":"main","skipOnMobile":true},{"path":".kh/c.csv","dashboard":"fin"}]}"#;
const NOW: &str = "2026-04-01T12:30:45+00:00[UTC]";
const CFG_PATH: &str = ".kh/.dashboard.config.json";

fn put_files(put: &mut dyn FnMut(&str, &str)) {
    put(CFG_PATH, CFG);
    for f in [".kh/a.todos.md", ".kh/b.todos.md", ".kh/c.csv", ".kh/d.md"] {
        put(f, "x\n");
    }
}

fn github() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    put_files(&mut |p, c| {
        kh.gh.put_file(p, c);
    });
    kh
}

fn local() -> (Kh, std::path::PathBuf) {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    let dir = kh.local();
    put_files(&mut |p, c| std::fs::write(dir.join(p), c).unwrap());
    kh.set("KH_DIR", dir.to_str().unwrap());
    (kh, dir)
}

fn config(kh: &Kh) -> serde_json::Value {
    serde_json::from_str(&kh.gh.file(CFG_PATH).unwrap()).unwrap()
}

#[test]
fn list_shows_dashboards_with_their_tiles() {
    let kh = github();
    let rows = kh.run(&["dash", "list"]).ok().lines();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["kind"], "dashboard");
    assert_eq!(rows[0]["id"], "main");
    assert_eq!(rows[0]["tiles"][1], ".kh/b.todos.md");
    let mobile = kh.run(&["dash", "list", "--mobile"]).ok().lines();
    assert_eq!(mobile[0]["tiles"].as_array().unwrap().len(), 1);
}

#[test]
fn list_without_a_file_is_the_implicit_main() {
    let kh = Kh::new();
    let rows = kh.run(&["dash", "list"]).ok().lines();
    assert_eq!((rows.len(), rows[0]["id"].as_str()), (1, Some("default")));
}

#[test]
fn add_rename_move_rm_on_github() {
    let kh = github();
    let o = kh.run(&["dash", "add", " Reading "]).ok().json();
    assert_eq!(o["action"], "dash.add");
    assert!(o["commit"].is_string());
    let id = o["id"].as_str().unwrap().to_string();
    assert_eq!(id, format!("d{}", 1_775_046_645_000_i64));
    kh.run(&["dash", "rename", &id, "Books"]).ok();
    kh.run(&["dash", "move", "Books", "0"]).ok();
    let c = config(&kh);
    assert_eq!(c["dashboards"][0]["name"], "Books");
    assert_eq!(c["theme"], "amethyst");
    kh.run(&["--yes", "dash", "rm", "Finance"]).ok();
    let c = config(&kh);
    assert_eq!(c["dashboards"].as_array().unwrap().len(), 2);
    assert_eq!(c["entries"].as_array().unwrap().len(), 2);
}

#[test]
fn rm_needs_confirmation_and_errors_are_typed() {
    let kh = github();
    assert_eq!(kh.run(&["dash", "rm", "fin"]).code, 2);
    assert_eq!(kh.run(&["--yes", "dash", "rm", "nope"]).code, 5);
    assert_eq!(kh.run(&["dash", "add", "  "]).code, 6);
    assert_eq!(kh.run(&["dash", "rename", "main"]).code, 2);
    kh.run(&["--yes", "dash", "rm", "fin"]).ok();
    assert_eq!(kh.run(&["--yes", "dash", "rm", "main"]).code, 6);
}

#[test]
fn tiles_add_move_mobile_rm() {
    let kh = github();
    kh.run(&["dash", "tile", "add", "main", ".kh/d.md"]).ok();
    assert_eq!(config(&kh)["entries"][3]["path"], ".kh/d.md");
    assert_eq!(
        kh.run(&["dash", "tile", "add", "main", ".kh/none.md"]).code,
        5
    );
    kh.run(&["dash", "tile", "move", "main", ".kh/a.todos.md", "Finance"])
        .ok();
    let c = config(&kh);
    assert_eq!(
        c["entries"].as_array().unwrap().last().unwrap()["dashboard"],
        "fin"
    );
    kh.run(&["dash", "tile", "mobile", "fin", ".kh/c.csv"]).ok();
    assert_eq!(config(&kh)["entries"][1]["skipOnMobile"], true);
    kh.run(&["dash", "tile", "rm", "fin", ".kh/c.csv"]).ok();
    assert_eq!(config(&kh)["entries"].as_array().unwrap().len(), 3);
    assert_eq!(kh.run(&["dash", "tile", "mobile", "fin", ".kh/zz"]).code, 5);
}

#[test]
fn local_edit_keeps_unknown_fields_and_dry_run_writes_nothing() {
    let (kh, dir) = local();
    kh.run(&["--dry-run", "dash", "add", "X"]).ok();
    assert_eq!(read(&dir.join(CFG_PATH)), CFG);
    kh.run(&["dash", "tile", "add", "fin", ".kh/d.md"]).ok();
    let text = read(&dir.join(CFG_PATH));
    assert!(text.starts_with("{\n  \"version\": 1,\n  \"theme\": \"amethyst\""));
    assert!(text.contains(".kh/d.md"));
}

#[test]
fn local_creates_the_config_and_refuses_broken_json() {
    let (kh, dir) = local();
    std::fs::remove_file(dir.join(CFG_PATH)).unwrap();
    kh.run(&["dash", "tile", "add", "default", ".kh/d.md"]).ok();
    assert!(read(&dir.join(CFG_PATH)).contains("\"default\""));
    std::fs::write(dir.join(CFG_PATH), "{oops").unwrap();
    let r = kh.run(&["dash", "add", "X"]);
    assert_eq!(r.code, 6);
    assert_eq!(read(&dir.join(CFG_PATH)), "{oops");
}

#[test]
fn recent_lists_files_newest_first() {
    let kh = github();
    let rows = kh.run(&["dash", "recent"]).ok().lines();
    let paths: Vec<_> = rows.iter().map(|r| r["path"].as_str().unwrap()).collect();
    assert_eq!(paths, [".kh/b.todos.md", ".kh/a.todos.md"]);
    assert_eq!(rows[0]["kind"], "recent");
}
