//! Modes `r`, `g`, `gw` against the fake GitHub (T4.8).

use palette_core::proto::{Effect, PluginMsg};
use serde_json::json;

use crate::harness::{Kit, Plugin};

fn start(kit: &Kit) -> Plugin {
    let p = Plugin::start(kit.setup());
    p.hello(&[]);
    p
}

fn items(msgs: &[PluginMsg]) -> Vec<palette_core::proto::Item> {
    msgs.iter()
        .flat_map(|m| match m {
            PluginMsg::Items { items, .. } => items.clone(),
            _ => vec![],
        })
        .collect()
}

fn opened(p: &Plugin) -> String {
    match p.next() {
        PluginMsg::Effect {
            effect: Effect::OpenUrl { url },
            ..
        } => url,
        m => panic!("expected open_url, got {m:?}"),
    }
}

fn repos_body() -> String {
    json!([
        {"full_name": "o/z", "description": null},
        {"full_name": "o/a", "description": "A repo"},
        {"full_name": "o/hot", "description": "Hot"}
    ])
    .to_string()
}

#[test]
fn repos_rank_by_eee_counts_with_twelve_children_and_open_url() {
    let kit = Kit::new();
    kit.gh.canned("/user/repos", 200, &repos_body());
    let counts = kit.env.home.join(".config/eee");
    std::fs::create_dir_all(&counts).unwrap();
    std::fs::write(counts.join("counts"), "o/hot 9\no/a 2\nbad\n").unwrap();
    let p = start(&kit);
    let m =
        p.ask(json!({"type":"query","id":1,"mode":"repos","text":"","submit":false,"main":false}));
    let its = items(&m);
    let ids: Vec<&str> = its.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["repos:o/hot", "repos:o/a", "repos:o/z"]);
    assert_eq!(its[1].subtitle.as_deref(), Some("A repo"));
    assert!(its[0].children);

    let m = p.ask(json!({"type":"children","id":2,"item":"repos:o/hot"}));
    let kids = items(&m);
    assert_eq!(kids.len(), 12);
    assert_eq!(kids[5].id, "repos:o/hot/commits/HEAD");
    assert_eq!(kids[0].title, "o/hot · Issues");

    p.send(json!({"type":"action","id":3,"action":"default","item":"repos:o/hot/commits/HEAD"}));
    assert_eq!(opened(&p), "https://github.com/o/hot/commits/HEAD");
    p.close();
}

#[test]
fn github_search_walks_repo_issues_term_to_a_search_url() {
    let kit = Kit::new();
    kit.gh.canned("/user/repos", 200, &repos_body());
    let p = start(&kit);
    let m =
        p.ask(json!({"type":"query","id":1,"mode":"github","text":"","submit":false,"main":false}));
    assert_eq!(items(&m).len(), 3);
    let m = p.ask(json!({"type":"children","id":2,"item":"github:o/a"}));
    let kids = items(&m);
    assert_eq!(kids[0].id, "github:o/a/issues");
    assert_eq!(
        kids[1].subtitle.as_deref(),
        Some("Search the pull requests of o/a")
    );

    let m = p.ask(json!({"type":"action","id":3,"action":"default","item":"github:o/a/pulls"}));
    assert!(
        m.iter()
            .any(|x| matches!(x, PluginMsg::Prompt { action, .. } if action == "search"))
    );
    p.send(
        json!({"type":"action","id":4,"action":"search","item":"github:o/a/pulls",
        "inputs":{"term":"flaky test"}}),
    );
    assert_eq!(
        opened(&p),
        "https://github.com/o/a/pulls?q=is%3Apr+flaky+test"
    );
    p.close();
}

#[test]
fn work_lists_each_item_once_in_groups_and_errors_when_empty() {
    let kit = Kit::new();
    let body = json!({"items": [
        {"number": 7, "title": "Fix", "html_url": "https://github.com/o/r/pull/7",
         "repository_url": "https://api.github.com/repos/o/r",
         "updated_at": "2026-09-24T08:00:00Z", "pull_request": {}}
    ]});
    kit.gh.canned("/search/issues", 200, &body.to_string());
    let p = start(&kit);
    let m = p.ask(
        json!({"type":"query","id":1,"mode":"github-work","text":"","submit":false,"main":false}),
    );
    let its = items(&m);
    assert_eq!(its.len(), 1);
    assert_eq!(its[0].id, "github-work:https://github.com/o/r/pull/7");
    assert_eq!(its[0].section.as_deref(), Some("Review requested"));
    assert_eq!(
        its[0].subtitle.as_deref(),
        Some("o/r#7 · pull request · updated 2026-09-24")
    );
    assert_eq!(kit.gh.count("GET", "/search/issues"), 3);
    p.send(json!({"type":"action","id":2,"action":"default",
        "item":"github-work:https://github.com/o/r/pull/7"}));
    assert_eq!(opened(&p), "https://github.com/o/r/pull/7");

    kit.gh.canned("/search/issues", 200, r#"{"items":[]}"#);
    let m = p.ask(
        json!({"type":"query","id":3,"mode":"github-work","text":"","submit":false,"main":false}),
    );
    assert!(
        m.iter()
            .any(|x| matches!(x, PluginMsg::Error { message, .. }
        if message == "Nothing on GitHub is waiting on you"))
    );
    p.close();
}
