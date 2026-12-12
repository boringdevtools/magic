//! Bookmarks, prompts, commands and contribute against the fake GitHub (T4.6).

use palette_core::proto::{Effect, Item, PluginMsg, StepKind};
use palette_kaihuman::cache::{self, Stamped};
use palette_kaihuman::modes::contribute;
use serde_json::json;

use crate::fake_github::query_param;
use crate::harness::{Kit, Plugin};

const BM: &str = ".kh/browser.bookmarks.json";
const BM_URL: &str = "/repos/o/r/contents/.kh/browser.bookmarks.json";
const HOUR: u64 = 60 * 60 * 1000;

fn file(titles: &[&str]) -> String {
    let entries: Vec<_> = titles
        .iter()
        .map(
            |t| json!({"id": t, "title": t, "url": format!("https://{t}.example/"), "tags": ["x"]}),
        )
        .collect();
    json!({ "bookmarks": entries }).to_string()
}

fn start(kit: &Kit) -> Plugin {
    let p = Plugin::start(kit.setup());
    p.hello(&["clipboard", "terminal"]);
    p
}

fn items(m: &[PluginMsg]) -> Vec<Item> {
    match m.last() {
        Some(PluginMsg::Items {
            items, more: false, ..
        }) => items.clone(),
        m => panic!("not a final items message: {m:?}"),
    }
}

fn query(p: &Plugin, id: u64, mode: &str, text: &str, main: bool) -> Vec<PluginMsg> {
    p.ask(json!({"type":"query","id":id,"mode":mode,"text":text,"main":main}))
}

fn titles(v: &[Item]) -> Vec<&str> {
    v.iter().map(|i| i.title.as_str()).collect()
}

fn cache_file(kit: &Kit, name: &str) -> std::path::PathBuf {
    kit.env.cache_file(name)
}

#[test]
fn bookmarks_are_cached_for_an_hour_then_revalidated_with_the_etag() {
    let kit = Kit::new();
    kit.gh.put_file(BM, &file(&["alpha", "beta"]));
    let p = start(&kit);
    let cf = cache_file(&kit, "bookmarks.json");

    let v = items(&query(&p, 1, "bookmarks", "", false));
    assert_eq!(titles(&v), ["alpha", "beta"]);
    assert_eq!(v[0].id, "bookmarks:alpha");
    assert_eq!(v[0].url.as_deref(), Some("https://alpha.example/"));
    assert!(v.iter().all(|i| i.score.is_none() && i.host_enter()));
    assert_eq!(kit.gh.count("GET", BM_URL), 1);
    let first = cache::read_json::<Stamped<serde_json::Value>>(&cf).unwrap();
    assert!(first.etag.is_some());

    // Inside the hour: no request.
    kit.clock.advance(HOUR - 1);
    query(&p, 2, "bookmarks", "", false);
    assert_eq!(kit.gh.count("GET", BM_URL), 1);

    // Stale: answered from the cache, revalidated behind it; unchanged = 304, restamped.
    kit.clock.advance(2);
    let v = items(&query(&p, 3, "bookmarks", "", false));
    assert_eq!(titles(&v), ["alpha", "beta"]);
    assert!(cache::wait_refresh(&cf, 5_000));
    let reqs: Vec<_> = kit
        .gh
        .requests()
        .into_iter()
        .filter(|r| r.path == BM_URL)
        .collect();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[1].header("if-none-match"), first.etag.as_deref());
    let second = cache::read_json::<Stamped<serde_json::Value>>(&cf).unwrap();
    assert_eq!(second.fetched_at, kit.clock.now());
    assert_eq!(second.etag, first.etag);

    // Changed on GitHub: the next stale answer is the old list, the one after is the new.
    kit.gh.put_file(BM, &file(&["gamma"]));
    kit.clock.advance(HOUR + 1);
    assert_eq!(
        titles(&items(&query(&p, 4, "bookmarks", "", false))),
        ["alpha", "beta"]
    );
    assert!(cache::wait_refresh(&cf, 5_000));
    assert_eq!(
        titles(&items(&query(&p, 5, "bookmarks", "", false))),
        ["gamma"]
    );
    p.close();
}

#[test]
fn a_repo_without_the_file_has_no_bookmarks_and_says_so() {
    let kit = Kit::new();
    let p = start(&kit);
    let m = query(&p, 1, "bookmarks", "", false);
    let PluginMsg::Items {
        items, empty_text, ..
    } = m.last().unwrap()
    else {
        panic!("{m:?}")
    };
    assert!(items.is_empty() && empty_text.is_some());
    p.close();
}

#[test]
fn a_broken_file_is_one_error() {
    let kit = Kit::new();
    kit.gh.put_file(BM, "{nope");
    let p = start(&kit);
    let m = query(&p, 1, "bookmarks", "", false);
    assert!(
        matches!(&m[..], [PluginMsg::Error { id: Some(1), message }] if message.contains("not valid JSON"))
    );
    p.close();
}

#[test]
fn no_token_is_one_error_for_every_mode() {
    let mut kit = Kit::new();
    kit.env.token = None;
    let p = start(&kit);
    for (i, mode) in ["bookmarks", "prompts", "commands"].iter().enumerate() {
        let m = query(&p, i as u64 + 1, mode, "", false);
        assert!(matches!(&m[..], [PluginMsg::Error { .. }]), "{mode}: {m:?}");
    }
    p.close();
}

#[test]
fn the_main_search_offers_a_code_search_that_runs_only_on_tab() {
    let kit = Kit::new();
    kit.gh.put_file(BM, &file(&["vitest"]));
    kit.gh.canned(
        "/search/code",
        200,
        r#"{"items":[{"path":"notes/a b.md","name":"a b.md"}]}"#,
    );
    let p = start(&kit);
    // No text, main: nothing to rank, no requests.
    assert!(items(&query(&p, 1, "bookmarks", "", true)).is_empty());

    // `b` fills the cache; the main search answers from it.
    query(&p, 20, "bookmarks", "", false);
    let v = items(&query(&p, 2, "bookmarks", "vit", true));
    assert_eq!(v[0].id, "bookmarks:search:vit");
    assert!(v[0].children && v[0].score.is_none());
    assert_eq!(v[1].title, "vitest");
    // Typing never searches.
    assert_eq!(kit.gh.count("GET", "/search/"), 0);
    // Not offered in the bookmarks-only mode.
    assert!(
        !items(&query(&p, 3, "bookmarks", "vit", false))
            .iter()
            .any(|i| i.children)
    );

    let m = p.ask(json!({"type":"children","id":4,"item":v[0].id}));
    let hits = items(&m);
    assert_eq!(hits[0].title, "a b.md");
    assert_eq!(hits[0].subtitle.as_deref(), Some("notes/a b.md"));
    assert_eq!(
        hits[0].url.as_deref(),
        Some("https://app.kaihuman.com/files/notes/a%20b.md?repo=o%2Fr")
    );
    let r = kit
        .gh
        .requests()
        .into_iter()
        .find(|r| r.path == "/search/code")
        .unwrap();
    assert_eq!(query_param(&r.query, "q").as_deref(), Some("vit repo:o/r"));

    // A rate limit is an error row, not a crash.
    kit.gh.canned("/search/code", 403, "{}");
    let m = p.ask(json!({"type":"children","id":5,"item":"bookmarks:search:vit"}));
    assert!(
        matches!(&m[..], [PluginMsg::Error { message, .. }] if message.contains("rate limited"))
    );
    p.close();
}

#[test]
fn a_recent_bookmark_replays_as_open_url() {
    let kit = Kit::new();
    kit.gh.put_file(BM, &file(&["alpha"]));
    let p = start(&kit);
    let m = p.ask(json!({"type":"action","id":1,"action":"default","item":"bookmarks:alpha"}));
    assert!(matches!(
        &m[0],
        PluginMsg::Effect { effect: Effect::OpenUrl { url }, .. } if url == "https://alpha.example/"
    ));
    assert!(matches!(m[1], PluginMsg::Done { id: 1, .. }));
    let m = p.ask(json!({"type":"action","id":2,"action":"default","item":"bookmarks:gone"}));
    assert!(matches!(&m[..], [PluginMsg::Error { .. }]));
    p.close();
}

#[test]
fn prompts_are_listed_cached_five_minutes_and_copied() {
    let kit = Kit::new();
    kit.gh
        .put_file("ai/a.prompts.md", "## Commit #git\n\nWrite it.\nThen stop.");
    kit.gh.put_file("README.md", "## Not a prompt");
    let p = start(&kit);
    let v = items(&query(&p, 1, "prompts", "", false));
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].id, "prompts:ai/a.prompts.md:0");
    assert_eq!(v[0].subtitle.as_deref(), Some("#git Write it."));
    assert_eq!(v[0].copy.as_deref(), Some("Write it.\nThen stop."));
    assert!(v[0].host_enter() && v[0].score.is_none());
    let trees = kit.gh.count("GET", "/repos/o/r/git/trees");
    assert_eq!(trees, 1);

    // Fresh: no tree request. Stale: still answers from the cache.
    kit.clock.advance(5 * 60 * 1000 - 1);
    query(&p, 2, "prompts", "", false);
    assert_eq!(kit.gh.count("GET", "/repos/o/r/git/trees"), 1);
    kit.gh.put_file("ai/b.prompts.md", "## Review\nLook.");
    kit.clock.advance(2);
    assert_eq!(items(&query(&p, 3, "prompts", "", false)).len(), 1);
    assert!(cache::wait_refresh(
        &cache_file(&kit, "prompts.json"),
        5_000
    ));
    assert_eq!(items(&query(&p, 4, "prompts", "", false)).len(), 2);

    // A recent replays as a copy.
    let m = p
        .ask(json!({"type":"action","id":5,"action":"default","item":"prompts:ai/a.prompts.md:0"}));
    assert!(matches!(
        &m[0],
        PluginMsg::Effect { effect: Effect::Copy { text, .. }, .. } if text == "Write it.\nThen stop."
    ));
    p.close();
}

#[test]
fn no_prompts_files_is_one_error() {
    let kit = Kit::new();
    kit.gh.put_file("README.md", "x");
    let p = start(&kit);
    let m = query(&p, 1, "prompts", "", false);
    assert!(
        matches!(&m[..], [PluginMsg::Error { message, .. }] if message.contains("No .prompts.md"))
    );
    let m = query(&p, 2, "commands", "", false);
    assert!(
        matches!(&m[..], [PluginMsg::Error { message, .. }] if message.contains("No .commands.md"))
    );
    p.close();
}

const OPS: &str =
    "## List a folder #files\n```sh\nls -la {{folder}}\n```\n\n## Wi-Fi on\nnmcli radio wifi on";
const OPS_ITEM: &str = "commands:ops.commands.md:0";

#[test]
fn commands_ask_for_their_placeholders_then_run() {
    let kit = Kit::new();
    kit.gh.put_file("ops.commands.md", OPS);
    let p = start(&kit);
    let v = items(&query(&p, 1, "commands", "", false));
    assert_eq!(titles(&v), ["List a folder", "Wi-Fi on"]);
    assert_eq!(v[0].id, OPS_ITEM);
    assert_eq!(
        v[0].actions
            .iter()
            .map(|a| a.id.as_str())
            .collect::<Vec<_>>(),
        ["copy", "terminal", "background"]
    );

    // Enter on a command with a placeholder: a prompt, nothing run.
    let m = p.ask(json!({"type":"action","id":2,"action":"default","item":OPS_ITEM}));
    let [
        PluginMsg::Prompt {
            action,
            item,
            steps,
            ..
        },
    ] = &m[..]
    else {
        panic!("{m:?}")
    };
    assert_eq!(
        (action.as_str(), item.as_deref()),
        ("default", Some(OPS_ITEM))
    );
    assert_eq!(steps.len(), 1);
    assert_eq!(
        (steps[0].name.as_str(), steps[0].kind),
        ("folder", StepKind::Text)
    );

    // The follow-up fills it in. Default = copy.
    let m = p.ask(json!({"type":"action","id":3,"action":"default","item":OPS_ITEM,"inputs":{"folder":"/tmp"}}));
    assert!(matches!(
        &m[0],
        PluginMsg::Effect { effect: Effect::Copy { text, .. }, .. } if text == "ls -la /tmp"
    ));
    assert!(matches!(m[1], PluginMsg::Done { id: 3, .. }));

    let m = p.ask(json!({"type":"action","id":4,"action":"terminal","item":OPS_ITEM,"inputs":{"folder":"/a b"}}));
    assert!(matches!(
        &m[0],
        PluginMsg::Effect { effect: Effect::RunTerminal { argv }, .. }
            if argv == &["sh", "-c", "ls -la /a b"]
    ));
    let m = p.ask(json!({"type":"action","id":5,"action":"background","item":OPS_ITEM,"inputs":{"folder":"."}}));
    assert!(matches!(
        &m[0],
        PluginMsg::Effect { effect: Effect::RunBackground { argv, notify: true }, .. }
            if argv == &["sh", "-c", "ls -la ."]
    ));

    // No placeholder: runs at once, no prompt.
    let m = p.ask(
        json!({"type":"action","id":6,"action":"background","item":"commands:ops.commands.md:1"}),
    );
    assert!(matches!(
        &m[0],
        PluginMsg::Effect { effect: Effect::RunBackground { argv, .. }, .. }
            if argv == &["sh", "-c", "nmcli radio wifi on"]
    ));
    assert!(matches!(m[1], PluginMsg::Done { id: 6, .. }));

    let m = p.ask(json!({"type":"action","id":7,"action":"explode","item":OPS_ITEM}));
    assert!(matches!(&m[..], [PluginMsg::Error { .. }]));
    p.close();
}

fn tools_of(m: &PluginMsg) -> Vec<String> {
    let PluginMsg::Ready { contribute, .. } = m else {
        panic!("{m:?}")
    };
    contribute
        .as_ref()
        .unwrap()
        .tools
        .iter()
        .map(|t| t.prefix.clone().unwrap())
        .collect()
}

#[test]
fn contribute_uses_the_cache_at_once_and_fetches_behind_it() {
    let kit = Kit::new();
    kit.gh.put_file(
        ".kh/command-palette.settings.json",
        r#"{"tools":[{"prefix":"j","name":"Jira","url":"https://j.example/?q={query}","params":[]}]}"#,
    );
    // First start: nothing cached, the defaults, and a fetch behind.
    let p = Plugin::start(kit.setup());
    let first = p.hello(&[]);
    assert_eq!(tools_of(&first), ["l", "e"]);
    let cf = cache_file(&kit, "palette-settings.json");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !cf.exists() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(cf.exists(), "settings were not fetched");
    p.close();

    // Next start: the cached file's tools; fresh, so no request.
    kit.gh.clear_log();
    let p = Plugin::start(kit.setup());
    assert_eq!(tools_of(&p.hello(&[])), ["j"]);
    assert_eq!(kit.gh.count("GET", "/repos/o/r/contents"), 0);
    p.close();

    // Stale: still the cached answer, refreshed behind (file now changed).
    kit.gh.put_file(
        ".kh/command-palette.settings.json",
        r#"{"tools":[{"prefix":"k2","name":"Two","url":"https://k.example/","params":[]}]}"#,
    );
    kit.clock.advance(5 * 60 * 1000 + 1);
    let p = Plugin::start(kit.setup());
    assert_eq!(tools_of(&p.hello(&[])), ["j"]);
    assert!(cache::wait_refresh(&cf, 5_000));
    p.close();
    let (cx, _) = kit.cx();
    assert_eq!(
        contribute::ready(&cx)
            .unwrap()
            .tools
            .iter()
            .map(|t| t.prefix.clone().unwrap())
            .collect::<Vec<_>>(),
        ["k2"]
    );
}

#[test]
fn the_main_search_never_shows_errors_and_never_waits_on_github() {
    let mut kit = Kit::new();
    kit.env.token = None;
    let p = start(&kit);
    // Not logged in: the unprefixed search stays quiet.
    let m = query(&p, 1, "bookmarks", "vit", true);
    assert!(
        matches!(&m[..], [PluginMsg::Items { items, .. }] if items.is_empty()),
        "{m:?}"
    );
    p.close();

    // Logged in, nothing cached yet: answers at once (offer only), the fetch runs behind.
    let kit = Kit::new();
    kit.gh.put_file(BM, &file(&["vitest"]));
    let p = start(&kit);
    let v = items(&query(&p, 2, "bookmarks", "vit", true));
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(v[0].id, "bookmarks:search:vit");
    let cache = kit.env.cache_file("bookmarks.json");
    let mut tries = 0;
    while !cache.is_file() && tries < 200 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        tries += 1;
    }
    let v = items(&query(&p, 3, "bookmarks", "vit", true));
    assert!(v.len() >= 2, "bookmarks after the background fetch: {v:?}");
    p.close();
}
