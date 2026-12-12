//! A2: `kh todo …` on the fake GitHub and on a temp local clone.

use crate::harness::{Kh, REPO};

const INBOX: &str = ".kh/inbox.todos.md";
const COMMITS: &str = "/repos/me/notes/git/commits";

/// Saturday noon UTC; `TZ=UTC` so the formats' local day is the same everywhere.
fn kh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", "2026-12-12T12:00:00Z").set("TZ", "UTC");
    kh
}

fn ids(r: &crate::harness::Run) -> Vec<String> {
    r.lines()
        .iter()
        .map(|l| l["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn add_writes_the_inbox_and_prints_the_result_object() {
    let kh = kh();
    let r = kh
        .run(&["todo", "add", "x", "--due", "2026-12-24", "--json"])
        .ok()
        .json();
    assert_eq!(r["ok"], true);
    assert_eq!(r["action"], "todo.add");
    assert_eq!(r["path"], INBOX);
    assert_eq!(r["id"].as_str().unwrap().len(), 8);
    assert!(r["commit"].is_string(), "{r}");
    let file = kh.gh.file(INBOX).unwrap();
    assert!(file.contains("- [ ] x\n"), "{file}");
    assert!(file.contains("::due:: 2026-12-24"), "{file}");
    assert!(file.contains(&format!("::id:: {}", r["id"].as_str().unwrap())));
}

#[test]
fn add_takes_list_tags_priority_repeat_note_and_link() {
    let kh = kh();
    kh.gh.put_file("work/work.todos.md", "- [ ] old\n");
    let r = kh
        .run(&[
            "todo",
            "add",
            "Call",
            "bank",
            "--list",
            "work",
            "--tag",
            "admin",
            "--priority",
            "high",
            "--repeat",
            "weekly",
            "--note",
            "ask about fees",
            "--link",
            "https://example.com/m/1",
        ])
        .ok()
        .json();
    assert_eq!(r["path"], "work/work.todos.md");
    let file = kh.gh.file("work/work.todos.md").unwrap();
    assert!(
        file.contains("- [ ] [Call bank](https://example.com/m/1) #admin ^high\n"),
        "{file}"
    );
    assert!(file.contains("::repeat:: weekly"), "{file}");
    assert!(file.contains("  > ask about fees\n"), "{file}");
    assert!(file.starts_with("- [ ] old\n"));
}

#[test]
fn add_stdin_ndjson_is_one_commit_per_run() {
    let kh = kh();
    let input =
        "{\"text\":\"one\",\"tags\":[\"a\"]}\n{\"text\":\"two\",\"due\":\"2026-12-25\"}\n\n";
    let r = kh
        .run_stdin(&["todo", "add", "--stdin", "--json"], Some(input))
        .ok()
        .json();
    assert_eq!(r["action"], "todo.add");
    assert_eq!(r["count"], 2);
    let file = kh.gh.file(INBOX).unwrap();
    assert!(file.contains("- [ ] one #a\n") && file.contains("- [ ] two\n"));
    assert_eq!(kh.gh.count("PUT", "/repos/me/notes/contents"), 1);
}

#[test]
fn add_without_text_is_usage() {
    let r = kh().run(&["todo", "add"]);
    assert_eq!(r.code, 2, "{r:?}");
    assert_eq!(r.error()["error"]["code"], "usage");
}

#[test]
fn list_view_today_has_due_today_and_overdue() {
    let kh = kh();
    kh.gh.put_file(
        INBOX,
        "- [ ] late\n::due:: 2026-12-01 ::id:: aaaaaaa1\n- [ ] now\n::due:: 2026-12-12 ::id:: aaaaaaa2\n- [ ] later\n::due:: 2026-12-30 ::id:: aaaaaaa3\n- [ ] none\n::id:: aaaaaaa4\n- [x] fin\n::due:: 2026-12-12 ::id:: aaaaaaa5\n",
    );
    let r = kh.run(&["todo", "list", "--view", "today"]).ok();
    assert_eq!(ids(&r), ["aaaaaaa1", "aaaaaaa2"]);
    let first = &r.lines()[0];
    assert_eq!(first["kind"], "todo");
    assert_eq!(first["text"], "late");
    assert_eq!(first["due"], "2026-12-01");
    assert_eq!(first["due_state"], "overdue");

    let all = kh.run(&["todo", "list"]).ok();
    assert_eq!(ids(&all).len(), 4, "open items only");
    let done = kh.run(&["todo", "list", "--view", "done"]).ok();
    assert_eq!(ids(&done), ["aaaaaaa5"]);
    let lim = kh
        .run(&["todo", "list", "--sort", "due", "--limit", "2"])
        .ok();
    assert_eq!(ids(&lim), ["aaaaaaa1", "aaaaaaa2"]);
    let inbox = kh.run(&["todo", "list", "--view", "inbox"]).ok();
    assert_eq!(ids(&inbox).len(), 4);
}

#[test]
fn list_filters_by_tag_list_status_and_scope() {
    let kh = kh();
    kh.gh.put_file(
        INBOX,
        "- [ ] a #x\n::id:: aaaaaaa1\n- [>] b\n::id:: aaaaaaa2\n",
    );
    kh.gh.put_file(
        ".kh/business/clients/acme/todos.todos.md",
        "- [ ] c\n::id:: bbbbbbb1\n",
    );
    assert_eq!(
        ids(&kh.run(&["todo", "list", "--tag", "x"]).ok()),
        ["aaaaaaa1"]
    );
    assert_eq!(
        ids(&kh.run(&["todo", "list", "--status", "in-progress"]).ok()),
        ["aaaaaaa2"]
    );
    assert_eq!(
        ids(&kh.run(&["todo", "list", "--scope", "business"]).ok()),
        ["bbbbbbb1"]
    );
    assert_eq!(
        ids(&kh.run(&["todo", "list", "--scope", "personal"]).ok()).len(),
        2
    );
    assert_eq!(
        ids(&kh.run(&["todo", "list", "--list", "inbox"]).ok()).len(),
        2
    );
    assert_eq!(kh.run(&["todo", "list", "--list", "nope"]).code, 5);
    assert_eq!(kh.run(&["todo", "list", "--view", "nope"]).code, 2);
}

#[test]
fn done_on_a_recurring_todo_moves_the_due_date() {
    let kh = kh();
    kh.gh.put_file(
        INBOX,
        "- [ ] water\n::due:: 2026-12-12 ::repeat:: daily ::id:: aaaaaaa1\n- [ ] once\n::id:: aaaaaaa2\n",
    );
    let r = kh.run(&["todo", "done", "aaaaaaa1"]).ok().json();
    assert_eq!(r["action"], "todo.done");
    assert_eq!(r["id"], "aaaaaaa1");
    assert_eq!(r["status"], "backlog");
    assert_eq!(r["due"], "2026-12-13");
    let file = kh.gh.file(INBOX).unwrap();
    assert!(file.contains("::due:: 2026-12-13"), "{file}");
    assert!(file.contains("::done:: 2026-12-12"), "{file}");

    let r = kh.run(&["todo", "done", "aaaaaaa2"]).ok().json();
    assert_eq!(r["status"], "done");
    assert!(kh.gh.file(INBOX).unwrap().contains("- [x] once"));
    let r = kh.run(&["todo", "undone", "aaaaaaa2"]).ok().json();
    assert_eq!(r["status"], "backlog");
    assert!(kh.gh.file(INBOX).unwrap().contains("- [ ] once"));
}

#[test]
fn move_between_files_is_exactly_one_commit() {
    let kh = kh();
    kh.gh.put_file(
        INBOX,
        "- [ ] a\n::id:: aaaaaaa1\n- [ ] b\n::id:: aaaaaaa2\n",
    );
    kh.gh
        .put_file("work/work.todos.md", "- [ ] w\n::id:: wwwwwwww\n");
    let r = kh
        .run(&[
            "todo", "move", "aaaaaaa1", "--to", "work", "--before", "wwwwwwww",
        ])
        .ok()
        .json();
    assert_eq!(r["action"], "todo.move");
    assert_eq!(r["paths"].as_array().unwrap().len(), 2);
    assert_eq!(kh.gh.count("POST", COMMITS), 1);
    assert_eq!(kh.gh.count("PUT", "/repos/me/notes/contents"), 0);
    let work = kh.gh.file("work/work.todos.md").unwrap();
    assert!(
        work.find("- [ ] a").unwrap() < work.find("- [ ] w").unwrap(),
        "{work}"
    );
    assert!(!kh.gh.file(INBOX).unwrap().contains("- [ ] a"));
    assert!(kh.gh.file(INBOX).unwrap().contains("- [ ] b"));
}

#[test]
fn move_within_a_file_reorders() {
    let kh = kh();
    kh.gh.put_file(
        INBOX,
        "- [ ] a\n::id:: aaaaaaa1\n- [ ] b\n::id:: aaaaaaa2\n",
    );
    kh.run(&["todo", "move", "aaaaaaa2", "--before", "aaaaaaa1"])
        .ok();
    let f = kh.gh.file(INBOX).unwrap();
    assert!(
        f.find("- [ ] b").unwrap() < f.find("- [ ] a").unwrap(),
        "{f}"
    );
}

#[test]
fn a_conflict_reapplies_the_edit_once() {
    let kh = kh();
    kh.gh.put_file(INBOX, "- [ ] a\n::id:: aaaaaaa1\n");
    kh.gh.fail_once("PUT", "/repos/me/notes/contents", 409);
    let r = kh.run(&["todo", "done", "aaaaaaa1"]).ok().json();
    assert_eq!(r["status"], "done");
    assert!(kh.gh.file(INBOX).unwrap().contains("- [x] a"));
}

#[test]
fn rm_needs_yes_without_a_tty() {
    let kh = kh();
    kh.gh.put_file(INBOX, "- [ ] a\n::id:: aaaaaaa1\n");
    let r = kh.run(&["todo", "rm", "aaaaaaa1"]);
    assert_eq!(r.code, 2, "{r:?}");
    assert_eq!(r.error()["error"]["code"], "usage");
    assert!(kh.gh.file(INBOX).unwrap().contains("- [ ] a"));
    let r = kh.run(&["todo", "rm", "aaaaaaa1", "--yes"]).ok().json();
    assert_eq!(r["action"], "todo.rm");
    assert!(!kh.gh.file(INBOX).unwrap().contains("- [ ] a"));
}

#[test]
fn an_unknown_id_is_not_found() {
    let kh = kh();
    kh.gh.put_file(INBOX, "- [ ] a\n::id:: aaaaaaa1\n");
    for args in [
        &["todo", "show", "zzzzzzzz"][..],
        &["todo", "done", "zzzzzzzz"],
        &["todo", "rm", "zzzzzzzz", "--yes"],
        &["todo", "due", "zzzzzzzz", "today"],
    ] {
        let r = kh.run(args);
        assert_eq!(r.code, 5, "{args:?} {r:?}");
        assert_eq!(r.error()["error"]["code"], "not_found");
    }
}

#[test]
fn update_and_due_presets() {
    let kh = kh();
    kh.gh.put_file(
        INBOX,
        "- [ ] a #old\n::due:: 2026-12-20T09:30 ::id:: aaaaaaa1\n",
    );
    let r = kh
        .run(&[
            "todo",
            "update",
            "aaaaaaa1",
            "--text",
            "b",
            "--add-tag",
            "new",
            "--rm-tag",
            "old",
            "--priority",
            "super-high",
            "--status",
            "in-progress",
        ])
        .ok()
        .json();
    assert_eq!(r["action"], "todo.update");
    let f = kh.gh.file(INBOX).unwrap();
    assert!(f.contains("- [>] b #new ^super-high"), "{f}");
    kh.run(&["todo", "update", "aaaaaaa1", "--no-priority", "--no-due"])
        .ok();
    let f = kh.gh.file(INBOX).unwrap();
    assert!(
        f.contains("- [>] b #new\n") && !f.contains("::due::"),
        "{f}"
    );
    assert_eq!(kh.run(&["todo", "update", "aaaaaaa1"]).code, 2);

    let due = |when: &str| {
        kh.run(&["todo", "due", "aaaaaaa1", when]).ok().json()["due"]
            .as_str()
            .map(str::to_string)
    };
    assert_eq!(due("tomorrow").as_deref(), Some("2026-12-13"));
    assert_eq!(due("mon").as_deref(), Some("2026-12-14"));
    assert_eq!(due("sat").as_deref(), Some("2026-12-19"));
    assert_eq!(due("+2w").as_deref(), Some("2026-12-26"));
    assert_eq!(due("2027-01-05").as_deref(), Some("2027-01-05"));
    assert_eq!(due("none"), None);
    assert_eq!(kh.run(&["todo", "due", "aaaaaaa1", "someday"]).code, 2);
}

#[test]
fn lists_and_colors() {
    let kh = kh();
    kh.gh.put_file(INBOX, "- [ ] a\n::id:: aaaaaaa1\n");
    let r = kh
        .run(&["todo", "list-new", "Home", "--color", "teal"])
        .ok()
        .json();
    assert_eq!(r["action"], "todo.list-new");
    assert_eq!(r["path"], ".kh/Home.todos.md");
    assert!(
        kh.gh
            .file(".kh/Home.todos.md")
            .unwrap()
            .contains("color: teal")
    );
    assert_eq!(kh.run(&["todo", "list-new", "Home"]).code, 4);
    kh.run(&["todo", "list-set", "home", "--color", "red"]).ok();
    assert!(
        kh.gh
            .file(".kh/Home.todos.md")
            .unwrap()
            .contains("color: red")
    );
    assert_eq!(
        kh.run(&["todo", "list-set", "home", "--color", "mauve"])
            .code,
        2
    );
    let l = kh.run(&["todo", "lists"]).ok().lines();
    assert_eq!(l.len(), 2);
    let home = l.iter().find(|x| x["name"] == "Home").unwrap();
    assert_eq!(
        (home["color"].as_str(), home["open"].as_u64()),
        (Some("red"), Some(0))
    );
}

#[test]
fn find_show_and_stats() {
    let kh = kh();
    kh.gh.put_file(
        INBOX,
        "- [ ] Pay rent #money\n::due:: 2026-12-01 ::id:: aaaaaaa1\n- [x] rent car\n::id:: aaaaaaa2\n- [ ] other\n::id:: aaaaaaa3\n",
    );
    assert_eq!(
        ids(&kh.run(&["todo", "find", "RENT"]).ok()),
        ["aaaaaaa1", "aaaaaaa2"]
    );
    let s = kh.run(&["todo", "show", "aaaaaaa1"]).ok().json();
    assert_eq!(
        (s["text"].as_str(), s["tags"][0].as_str()),
        (Some("Pay rent"), Some("money"))
    );
    let st = kh.run(&["todo", "stats"]).ok().json();
    assert_eq!(st["total"], 3);
    assert_eq!(st["open"], 2);
    assert_eq!(st["done"], 1);
    assert_eq!(st["overdue"], 1);
}

#[test]
fn milestones_and_overview() {
    let kh = kh();
    kh.gh.put_file(INBOX, "- [ ] a !v1\n::id:: aaaaaaa1\n");
    let r = kh
        .run(&[
            "todo",
            "milestone",
            "add",
            "inbox",
            "Launch",
            "--id",
            "v1",
            "--due",
            "2026-12-31",
        ])
        .ok()
        .json();
    assert_eq!(r["action"], "todo.milestone-add");
    let m = kh.run(&["todo", "milestone", "list"]).ok().json();
    assert_eq!(
        (m["id"].as_str(), m["due"].as_str()),
        (Some("v1"), Some("2026-12-31"))
    );
    kh.run(&["todo", "milestone", "rm", "inbox", "v1"]).ok();
    let f = kh.gh.file(INBOX).unwrap();
    assert!(!f.contains("milestones") && !f.contains("!v1"), "{f}");
    assert_eq!(kh.run(&["todo", "milestone", "rm", "inbox", "v1"]).code, 5);

    let o = kh.run(&["todo", "overview", "show"]).ok().json();
    assert_eq!(o["overdue_days"], 7);
    kh.run(&[
        "todo",
        "overview",
        "set",
        "--overdue-days",
        "3",
        "--scope",
        "business",
        "--show-done",
        "true",
    ])
    .ok();
    let o = kh.run(&["todo", "overview", "show"]).ok().json();
    assert_eq!(
        (
            o["overdue_days"].as_u64(),
            o["scope"].as_str(),
            o["show_done"].as_bool()
        ),
        (Some(3), Some("business"), Some(true))
    );
}

#[test]
fn assign_ids_adds_the_missing_ones() {
    let kh = kh();
    kh.gh.put_file(INBOX, "- [ ] a\n- [ ] b\n::id:: aaaaaaa1\n");
    let r = kh.run(&["todo", "assign-ids"]).ok().json();
    assert_eq!(r["count"], 1);
    assert_eq!(kh.gh.file(INBOX).unwrap().matches("::id::").count(), 2);
    assert_eq!(kh.run(&["todo", "assign-ids"]).ok().json()["count"], 0);
}

#[test]
fn client_todo_goes_to_the_client_file() {
    let kh = kh();
    kh.gh
        .put_file(".kh/business/clients/acme/client.yaml", "name: Acme\n");
    let r = kh
        .run(&["todo", "add", "send offer", "--client", "acme"])
        .ok()
        .json();
    assert_eq!(r["path"], ".kh/business/clients/acme/todos.todos.md");
    let r = kh.run(&["todo", "add", "x", "--client", "nobody"]);
    assert_eq!(r.code, 5);
}

#[test]
fn works_on_a_local_clone_too() {
    let mut kh = kh();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    let r = kh
        .run(&["todo", "add", "local one", "--due", "2026-12-12"])
        .ok()
        .json();
    let id = r["id"].as_str().unwrap().to_string();
    assert!(crate::harness::read(&dir.join(INBOX)).contains("- [ ] local one"));
    let l = kh.run(&["todo", "list", "--view", "today"]).ok();
    assert_eq!(ids(&l), std::slice::from_ref(&id));
    kh.run(&["todo", "done", &id]).ok();
    assert!(crate::harness::read(&dir.join(INBOX)).contains("- [x] local one"));
    assert_eq!(kh.gh.count("PUT", "/repos"), 0, "never touched GitHub");
    let _ = REPO;
}

#[test]
fn dry_run_writes_nothing() {
    let kh = kh();
    kh.gh.put_file(INBOX, "- [ ] a\n::id:: aaaaaaa1\n");
    kh.run(&["--dry-run", "todo", "done", "aaaaaaa1"]).ok();
    assert!(kh.gh.file(INBOX).unwrap().contains("- [ ] a"));
}

#[test]
fn due_presets_follow_the_kh_now_zone_not_the_system_zone() {
    let mut kh = Kh::new();
    // 2026-03-04 02:00 in Kiritimati (UTC+14) is still 2026-03-03 in UTC
    kh.set("KH_NOW", "2026-03-04T02:00:00+14:00[Pacific/Kiritimati]")
        .set("TZ", "UTC");
    let id = kh.run(&["todo", "add", "x"]).ok().json()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = kh.run(&["todo", "due", &id, "today"]).ok().json();
    assert_eq!(r["due"], "2026-03-04", "{r}");
}
