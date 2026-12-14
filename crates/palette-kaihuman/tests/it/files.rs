//! `f`, `id`, `q`, business offers and the global actions against the fake GitHub (T4.7).
//! There is no `ideas.rs` stub and no `mod ideas` line (owned by T4.1), so the ideas tests live here.

use palette_core::proto::{Effect, Item, PluginMsg};
use palette_kaihuman::config::Settings;
use palette_kaihuman::formats::ideas::{IdeaEdit, NewIdea, new_idea};
use serde_json::json;

use crate::harness::{Kit, Plugin};

fn start(kit: &Kit) -> Plugin {
    let p = Plugin::start(kit.setup());
    p.hello(&[]);
    p
}

fn items(m: &[PluginMsg]) -> Vec<Item> {
    match m.last() {
        Some(PluginMsg::Items { items, .. }) => items.clone(),
        other => panic!("not items: {other:?} in {m:?}"),
    }
}

fn titles(m: &[PluginMsg]) -> Vec<String> {
    items(m).into_iter().map(|i| i.title).collect()
}

fn ids(m: &[PluginMsg]) -> Vec<String> {
    items(m).into_iter().map(|i| i.id).collect()
}

fn toast(m: &[PluginMsg]) -> String {
    match m.last() {
        Some(PluginMsg::Done { toast, .. }) => toast.clone().unwrap_or_default(),
        other => panic!("not done: {other:?} in {m:?}"),
    }
}

fn error(m: &[PluginMsg]) -> String {
    match m.last() {
        Some(PluginMsg::Error { message, .. }) => message.clone(),
        other => panic!("not an error: {other:?}"),
    }
}

fn query(p: &Plugin, id: u64, mode: &str, text: &str) -> Vec<PluginMsg> {
    p.ask(json!({"type":"query","id":id,"mode":mode,"text":text,"submit":false,"main":false}))
}

fn act(
    p: &Plugin,
    id: u64,
    action: &str,
    item: Option<&str>,
    inputs: serde_json::Value,
) -> Vec<PluginMsg> {
    let mut v = json!({"type":"action","id":id,"action":action,"inputs":inputs});
    if let Some(item) = item {
        v["item"] = item.into();
    }
    p.ask(v)
}

// --- f ----------------------------------------------------------------------------------------

#[test]
fn files_lists_the_entry_files_sorted_with_children() {
    let kit = Kit::new();
    kit.gh.put_file("work/Inbox.TODOS.md", "");
    kit.gh.put_file("notes.md", "x");
    kit.gh.put_file("a.events.csv", "");
    let p = start(&kit);
    let m = query(&p, 1, "files", "");
    assert_eq!(titles(&m), ["a.events.csv", "Inbox.TODOS.md"]);
    let list = items(&m);
    assert_eq!(list[1].id, "files:file:work/Inbox.TODOS.md");
    assert_eq!(list[1].subtitle.as_deref(), Some("work/Inbox.TODOS.md"));
    assert!(list.iter().all(|i| i.children));
    p.close();
}

#[test]
fn files_with_nothing_to_add_to_is_an_error() {
    let kit = Kit::new();
    kit.gh.put_file("notes.md", "x");
    let p = start(&kit);
    let m = query(&p, 1, "files", "");
    assert_eq!(
        error(&m),
        "No todo lists, action logs, events, prompts or commands yet"
    );
    p.close();
}

#[test]
fn files_children_open_in_the_console_or_add_an_entry() {
    let kit = Kit::new();
    kit.gh.put_file("work/inbox.todos.md", "");
    let p = start(&kit);
    let m = p.ask(json!({"type":"children","id":1,"item":"files:file:work/inbox.todos.md"}));
    let list = items(&m);
    assert_eq!(list[0].title, "Open inbox.todos.md in Kaihuman");
    assert_eq!(
        list[0].url.as_deref(),
        Some("https://app.kaihuman.com/files/work/inbox.todos.md?repo=o%2Fr")
    );
    assert_eq!(list[1].title, "Add a todo…");
    assert_eq!(list[1].id, "files:add:work/inbox.todos.md");
    // Enter on the file itself shows the same choices.
    let m = act(
        &p,
        2,
        "default",
        Some("files:file:work/inbox.todos.md"),
        json!({}),
    );
    assert_eq!(
        ids(&m),
        [
            "files:open:work/inbox.todos.md",
            "files:add:work/inbox.todos.md"
        ]
    );
    p.close();
}

#[test]
fn files_add_creates_a_todo_file_that_is_not_there_yet() {
    let kit = Kit::new();
    let p = start(&kit);
    let m = act(
        &p,
        1,
        "add",
        Some("files:add:notes/quick.todos.md"),
        json!({"a0": "buy milk"}),
    );
    assert_eq!(toast(&m), "Added a todo to notes/quick.todos.md");
    let text = kit.gh.file("notes/quick.todos.md").unwrap();
    assert!(text.contains("buy milk"), "{text}");
    p.close();
}

#[test]
fn files_add_asks_then_writes_over_the_version_read() {
    let kit = Kit::new();
    kit.gh.put_file("work/inbox.todos.md", "");
    let p = start(&kit);
    let m = act(
        &p,
        1,
        "default",
        Some("files:add:work/inbox.todos.md"),
        json!({}),
    );
    let PluginMsg::Prompt {
        action,
        item,
        steps,
        title,
        ..
    } = &m[0]
    else {
        panic!("{m:?}")
    };
    assert_eq!(action, "add");
    assert_eq!(item.as_deref(), Some("files:add:work/inbox.todos.md"));
    assert_eq!(title, "Add a todo to inbox.todos.md");
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].label, "What needs to be done? #tags");
    let m = act(
        &p,
        2,
        "add",
        Some("files:add:work/inbox.todos.md"),
        json!({steps[0].name.clone(): "buy milk #home"}),
    );
    assert_eq!(toast(&m), "Added a todo to work/inbox.todos.md");
    let text = kit.gh.file("work/inbox.todos.md").unwrap();
    assert!(text.contains("buy milk"), "{text}");
    assert!(text.contains("home"), "{text}");
    // A second entry reads the new version and keeps the first.
    act(
        &p,
        3,
        "add",
        Some("files:add:work/inbox.todos.md"),
        json!({steps[0].name.clone(): "call"}),
    );
    let text = kit.gh.file("work/inbox.todos.md").unwrap();
    assert!(text.contains("buy milk") && text.contains("call"), "{text}");
    p.close();
}

#[test]
fn files_event_prompts_start_with_initial_values_and_bad_answers_say_why() {
    let kit = Kit::new();
    kit.gh.put_file("cal.events.csv", "");
    let p = start(&kit);
    let m = act(
        &p,
        1,
        "default",
        Some("files:add:cal.events.csv"),
        json!({}),
    );
    let PluginMsg::Prompt { steps, .. } = &m[0] else {
        panic!("{m:?}")
    };
    assert_eq!(steps.len(), 4);
    assert_eq!(steps[1].value.as_deref(), Some("general"));
    assert_eq!(steps[2].value.as_ref().map(String::len), Some(10));
    assert_eq!(steps[3].value, None);
    let n: Vec<String> = steps.iter().map(|s| s.name.clone()).collect();
    let m = act(
        &p,
        2,
        "add",
        Some("files:add:cal.events.csv"),
        json!({n[0].clone(): "Trip", n[1].clone(): "general", n[2].clone(): "nope"}),
    );
    assert_eq!(error(&m), "nope: not a date (YYYY-MM-DD)");
    let m = act(
        &p,
        3,
        "add",
        Some("files:add:cal.events.csv"),
        json!({n[0].clone(): "Trip", n[1].clone(): "general", n[2].clone(): "2026-09-24"}),
    );
    assert_eq!(toast(&m), "Added an event to cal.events.csv");
    assert!(kit.gh.file("cal.events.csv").unwrap().contains("Trip"));
    p.close();
}

#[test]
fn files_refuse_paths_the_palette_does_not_add_to() {
    let kit = Kit::new();
    let p = start(&kit);
    for path in ["notes.md", "../x.todos.md", "/x.todos.md"] {
        let m = act(
            &p,
            1,
            "add",
            Some(&format!("files:add:{path}")),
            json!({"a0": "x"}),
        );
        assert!(error(&m).starts_with("Refusing to"), "{path}: {m:?}");
    }
    assert!(kit.gh.files().is_empty());
    p.close();
}

// --- id ---------------------------------------------------------------------------------------

fn idea(kit: &Kit, title: &str, at_ms: i64, notes: &[&str]) -> String {
    let zone = jiff::tz::TimeZone::system();
    let now = jiff::Timestamp::from_millisecond(at_ms)
        .unwrap()
        .to_zoned(zone);
    let edit = IdeaEdit {
        now,
        author: "claude".into(),
    };
    let f = new_idea(
        &NewIdea {
            title: title.into(),
            ..NewIdea::default()
        },
        &edit,
    )
    .unwrap();
    let mut content = f.content;
    for n in notes {
        content = palette_kaihuman::formats::ideas::log_idea(&content, n, &edit).unwrap();
    }
    kit.gh.put_file(&f.path, &content);
    f.slug.as_str().to_string()
}

#[test]
fn ideas_list_open_ones_by_last_activity() {
    let kit = Kit::new();
    let day = 86_400_000;
    let now = 1_700_000_000_000;
    idea(&kit, "Old idea", now - 40 * day, &[]);
    idea(&kit, "Palette sync", now - 2 * day, &[]);
    idea(&kit, "Fresh one", now - day / 2, &[]);
    let p = start(&kit);
    let m = query(&p, 1, "ideas", "");
    assert_eq!(titles(&m), ["Fresh one", "Palette sync", "Old idea"]);
    let first = &items(&m)[0];
    assert_eq!(first.id, "ideas:idea:fresh-one");
    assert_eq!(
        first.url.as_deref(),
        Some("https://app.kaihuman.com/files/.kh/ideas/fresh-one.md?repo=o%2Fr")
    );
    assert!(first.subtitle.as_deref().unwrap().contains("fresh-one"));
    p.close();
}

#[test]
fn ideas_search_offers_a_new_idea_unless_the_title_exists() {
    let kit = Kit::new();
    let slug = idea(&kit, "Palette sync", 1_700_000_000_000, &[]);
    assert_eq!(slug, "palette-sync");
    let p = start(&kit);
    let m = query(&p, 1, "ideas", "sync");
    assert_eq!(titles(&m), ["New idea: sync", "Palette sync"]);
    assert_eq!(items(&m)[0].id, "ideas:new:sync");
    let m = query(&p, 2, "ideas", "palette-sync");
    assert_eq!(titles(&m), ["Palette sync"]);
    let m = query(&p, 3, "ideas", "PALETTE SYNC");
    assert_eq!(titles(&m), ["Palette sync"]);
    let m = query(&p, 4, "ideas", "zzz");
    assert_eq!(titles(&m), ["New idea: zzz"]);
    p.close();
}

#[test]
fn ideas_slug_colon_text_offers_a_log_line_only_for_a_known_slug() {
    let kit = Kit::new();
    idea(&kit, "Palette sync", 1_700_000_000_000, &[]);
    let p = start(&kit);
    let m = query(&p, 1, "ideas", "palette-sync: tried CRDTs");
    assert_eq!(
        titles(&m),
        ["Log on palette-sync: tried CRDTs", "Palette sync"]
    );
    assert_eq!(items(&m)[0].id, "ideas:log:palette-sync:tried CRDTs");
    let m = query(&p, 2, "ideas", "other: tried CRDTs");
    assert_eq!(titles(&m), ["New idea: other: tried CRDTs"]);
    p.close();
}

#[test]
fn ideas_new_is_create_only_and_written_as_human() {
    let kit = Kit::new();
    let p = start(&kit);
    let m = act(&p, 1, "default", Some("ideas:new:Dark mode"), json!({}));
    assert_eq!(toast(&m), "New idea dark-mode");
    let text = kit.gh.file(".kh/ideas/dark-mode.md").unwrap();
    assert!(
        text.contains("title: Dark mode") || text.contains("Dark mode"),
        "{text}"
    );
    assert!(text.contains("· human ·"), "{text}");
    let m = act(&p, 2, "default", Some("ideas:new:Dark mode"), json!({}));
    assert_eq!(
        error(&m),
        "There is an idea dark-mode already — “dark-mode: …” logs on it"
    );
    p.close();
}

#[test]
fn ideas_log_writes_over_the_listed_version() {
    let kit = Kit::new();
    idea(&kit, "Palette sync", 1_700_000_000_000, &[]);
    let p = start(&kit);
    let m = act(
        &p,
        1,
        "default",
        Some("ideas:log:palette-sync:tried CRDTs"),
        json!({}),
    );
    assert_eq!(toast(&m), "Logged on palette-sync");
    let text = kit.gh.file(".kh/ideas/palette-sync.md").unwrap();
    assert!(text.contains("· human · tried CRDTs"), "{text}");
    let m = act(&p, 2, "default", Some("ideas:log:nope-x:hi"), json!({}));
    assert_eq!(error(&m), "There is no idea nope-x");
    p.close();
}

#[test]
fn ideas_read_only_the_files_whose_blob_changed() {
    let kit = Kit::new();
    idea(&kit, "Palette sync", 1_700_000_000_000, &[]);
    idea(&kit, "Other", 1_700_000_000_000, &[]);
    let p = start(&kit);
    query(&p, 1, "ideas", "");
    assert_eq!(
        kit.gh
            .count("GET", "/repos/o/r/contents/.kh/ideas/palette-sync.md"),
        1
    );
    query(&p, 2, "ideas", "");
    assert_eq!(
        kit.gh
            .count("GET", "/repos/o/r/contents/.kh/ideas/palette-sync.md"),
        1
    );
    assert_eq!(
        kit.gh.count("GET", "/repos/o/r/contents/.kh/ideas"),
        4,
        "folder listed each time"
    );
    // A changed file is read again.
    let text = kit.gh.file(".kh/ideas/other.md").unwrap();
    kit.gh
        .put_file(".kh/ideas/other.md", &format!("{text}\nmore\n"));
    query(&p, 3, "ideas", "");
    assert_eq!(
        kit.gh
            .count("GET", "/repos/o/r/contents/.kh/ideas/palette-sync.md"),
        1
    );
    assert_eq!(
        kit.gh
            .count("GET", "/repos/o/r/contents/.kh/ideas/other.md"),
        2
    );
    p.close();
}

// --- q ----------------------------------------------------------------------------------------

fn submit(p: &Plugin, id: u64, text: &str) -> Vec<PluginMsg> {
    p.ask(json!({"type":"query","id":id,"mode":"capture","text":text,"submit":true,"main":false}))
}

#[test]
fn capture_writes_one_create_only_file_in_the_inbox() {
    let kit = Kit::new();
    let p = start(&kit);
    let m = submit(&p, 1, "  Hello, \"World\"! thoughts\nmore text ");
    let path = ".kh/raw/1700000000000-hello-world-thoughts.md";
    assert_eq!(
        kit.gh.file(path).unwrap(),
        "---\ntitle: \"Hello, \\\"World\\\"! thoughts\"\nurl: ''\ndate: 2023-11-14\nprocessed: false\ntags: [general]\n---\n\nHello, \"World\"! thoughts\nmore text\n"
    );
    let list = items(&m);
    assert_eq!(list[0].id, format!("capture:{path}"));
    assert_eq!(list[0].title, "Captured “Hello, \"World\"! thoughts”");
    assert_eq!(
        list[0].url.as_deref(),
        Some(
            "https://app.kaihuman.com/files/.kh/raw/1700000000000-hello-world-thoughts.md?repo=o%2Fr"
        )
    );
    // Same millisecond, same words: never overwritten.
    let m = submit(&p, 2, "Hello, \"World\"! thoughts");
    assert_eq!(error(&m), format!("{path} already exists"));
    p.close();
}

#[test]
fn capture_refuses_blank_text_and_waits_for_enter() {
    let kit = Kit::new();
    let p = start(&kit);
    assert_eq!(error(&submit(&p, 1, "  \n ")), "Nothing to capture");
    // Typing alone writes nothing.
    let m = query(&p, 2, "capture", "a thought");
    assert!(items(&m).is_empty());
    assert!(kit.gh.files().is_empty());
    // Unprefixed search offers it; Enter writes it.
    let m = p.ask(json!({"type":"query","id":3,"mode":"capture","text":"a thought","main":true}));
    let list = items(&m);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "Capture “a thought”");
    assert!(kit.gh.files().is_empty());
    let m = act(&p, 4, "default", Some(&list[0].id), json!({}));
    assert_eq!(toast(&m), "Captured “a thought”");
    assert!(kit.gh.file(".kh/raw/1700000000000-a-thought.md").is_some());
    p.close();
}

#[test]
fn capture_names_a_symbol_only_text_note() {
    let kit = Kit::new();
    let p = start(&kit);
    submit(&p, 1, "!!!");
    assert!(kit.gh.file(".kh/raw/1700000000000-note.md").is_some());
    p.close();
}

// --- business ---------------------------------------------------------------------------------

const PROFILE: &str = "name: Jana Beispiel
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

fn business_kit() -> Kit {
    let kit = Kit::new();
    kit.gh.put_file(".kh/business/business.yaml", PROFILE);
    kit.gh
        .put_file(".kh/business/clients/acme-gmbh/client.yaml", CLIENT);
    kit
}

fn main_query(p: &Plugin, id: u64, text: &str) -> Vec<PluginMsg> {
    p.ask(json!({"type":"query","id":id,"mode":"business","text":text,"main":true}))
}

#[test]
fn business_offers_a_todo_and_writes_it_on_enter() {
    let kit = business_kit();
    let p = start(&kit);
    let m = main_query(&p, 1, "todo acme: send draft");
    let list = items(&m);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "Add todo for acme-gmbh: send draft");
    assert_eq!(
        list[0].subtitle.as_deref(),
        Some(".kh/business/clients/acme-gmbh/todos.todos.md")
    );
    assert!(
        kit.gh
            .file(".kh/business/clients/acme-gmbh/todos.todos.md")
            .is_none()
    );
    let m = act(&p, 2, "default", Some(&list[0].id), json!({}));
    assert_eq!(toast(&m), "Todo added for acme-gmbh");
    let text = kit
        .gh
        .file(".kh/business/clients/acme-gmbh/todos.todos.md")
        .unwrap();
    assert!(text.contains("send draft"), "{text}");
    p.close();
}

#[test]
fn business_logs_and_times() {
    let kit = business_kit();
    let p = start(&kit);
    let list = items(&main_query(&p, 1, "log acme: called"));
    assert_eq!(list[0].title, "Log for acme-gmbh: called");
    let m = act(&p, 2, "default", Some(&list[0].id), json!({}));
    assert_eq!(toast(&m), "Logged for acme-gmbh");
    assert!(
        kit.gh
            .file(".kh/business/clients/acme-gmbh/log.actionlog.md")
            .unwrap()
            .contains("called")
    );

    let list = items(&main_query(&p, 3, "timer acme"));
    assert_eq!(list[0].title, "Start timer for acme-gmbh");
    assert_eq!(
        list[0].subtitle.as_deref(),
        Some(".kh/business/time/running.yaml")
    );
    let m = act(&p, 4, "default", Some(&list[0].id), json!({}));
    assert_eq!(toast(&m), "Timer started for acme-gmbh");
    assert!(kit.gh.file(".kh/business/time/running.yaml").is_some());
    // One timer at a time, said in the console's words.
    let m = act(&p, 5, "default", Some(&list[0].id), json!({}));
    assert_eq!(
        error(&m),
        "timer: A timer is already running for acme-gmbh."
    );

    let list = items(&main_query(&p, 6, "stop timer"));
    assert_eq!(list[0].id, "business:stop-timer");
    assert_eq!(list[0].title, "Stop timer (opens form)");
    assert_eq!(
        list[0].url.as_deref(),
        Some("https://app.kaihuman.com/business/time/new?from=timer")
    );
    p.close();
}

#[test]
fn business_offers_nothing_for_other_text_or_without_a_profile() {
    let kit = business_kit();
    let p = start(&kit);
    assert!(items(&main_query(&p, 1, "hello")).is_empty());
    assert!(items(&main_query(&p, 2, "todo nobody: x")).is_empty());
    p.close();
    kit.gh.remove_file(".kh/business/business.yaml");
    let p = start(&kit);
    assert!(items(&main_query(&p, 3, "todo acme: x")).is_empty());
    p.close();
    // Unrelated text never reads the repo.
    let kit = business_kit();
    let p = start(&kit);
    main_query(&p, 4, "weather in oslo");
    // (`hello` itself may fetch the palette settings; only the business reads matter here.)
    let seen = kit.gh.requests();
    let business_reads = |r: &&_| {
        let r: &crate::fake_github::Seen = r;
        r.path.contains("/git/trees") || r.path.contains(".kh/business")
    };
    assert_eq!(seen.iter().filter(business_reads).count(), 0, "{seen:?}");
    p.close();
}

// --- actions ----------------------------------------------------------------------------------

#[test]
fn actions_open_the_console() {
    let kit = Kit::new();
    let p = start(&kit);
    p.send(json!({"type":"action","id":1,"action":"open-console"}));
    let m = p.until_terminal(1);
    assert!(
        m.iter().any(|m| matches!(m, PluginMsg::Effect { effect: Effect::OpenUrl { url }, .. } if url == "https://app.kaihuman.com")),
        "{m:?}"
    );
    assert_eq!(toast(&m), "Opening the console");
    p.close();
}

#[test]
fn actions_switch_repository_lists_known_repos_and_sets_one() {
    let kit = Kit::new();
    let mut s = Settings::load(&kit.env);
    s.use_repo("o/other", 2);
    s.use_repo("o/r", 3);
    s.save(&kit.env).unwrap();
    let p = start(&kit);
    let m = act(&p, 1, "switch-repo", None, json!({}));
    let list = items(&m);
    assert_eq!(ids(&m), ["repo:o/r", "repo:o/other"]);
    assert_eq!(list[0].subtitle.as_deref(), Some("current"));
    let m = act(&p, 2, "default", Some("repo:o/other"), json!({}));
    assert_eq!(toast(&m), "Now using o/other");
    assert_eq!(Settings::load(&kit.env).repo().as_deref(), Some("o/other"));
    let m = act(&p, 3, "default", Some("repo:not a repo"), json!({}));
    assert_eq!(error(&m), "not a repo is not an owner/name repository");
    p.close();
}

#[test]
fn actions_note_targets_come_from_the_dashboard_config() {
    let kit = Kit::new();
    kit.gh.put_file(
        ".lifeos/.dashboard.config.json",
        r#"{"files":{"quickNotes":["log/me.actionlog.md",".lifeos/dump.md"]}}"#,
    );
    let p = start(&kit);
    let m = act(&p, 1, "note", None, json!({}));
    assert_eq!(
        ids(&m),
        ["note:.lifeos/dump.md", "note:log/me.actionlog.md"]
    );
    p.close();
}

#[test]
fn actions_note_without_a_config_offers_the_default_dump() {
    let kit = Kit::new();
    let p = start(&kit);
    let m = act(&p, 1, "note", None, json!({}));
    assert_eq!(ids(&m), ["note:.lifeos/dump.md"]);
    // Plain files take a one-line note at the top.
    let m = act(&p, 2, "default", Some("note:.lifeos/dump.md"), json!({}));
    let PluginMsg::Prompt {
        action,
        item,
        steps,
        ..
    } = &m[0]
    else {
        panic!("{m:?}")
    };
    assert_eq!(
        (action.as_str(), item.as_deref()),
        ("note-add", Some("note:.lifeos/dump.md"))
    );
    assert_eq!(steps[0].label, "Note");
    let name = steps[0].name.clone();
    let m = act(
        &p,
        3,
        "note-add",
        Some("note:.lifeos/dump.md"),
        json!({name.clone(): "first"}),
    );
    assert_eq!(toast(&m), "Added to .lifeos/dump.md");
    act(
        &p,
        4,
        "note-add",
        Some("note:.lifeos/dump.md"),
        json!({name.clone(): "second"}),
    );
    assert_eq!(
        kit.gh.file(".lifeos/dump.md").unwrap(),
        "- second\n\n- first"
    );
    let m = act(
        &p,
        5,
        "note-add",
        Some("note:.lifeos/dump.md"),
        json!({name: "  "}),
    );
    assert_eq!(error(&m), "Nothing to add");
    let m = act(&p, 6, "note-add", Some("note:../x.md"), json!({"a0": "x"}));
    assert!(error(&m).starts_with("Refusing to write"), "{m:?}");
    p.close();
}

#[test]
fn actions_note_in_a_widget_file_asks_what_its_add_form_asks() {
    let kit = Kit::new();
    kit.gh.put_file(
        ".lifeos/.dashboard.config.json",
        r#"{"files":{"quickNotes":["log/me.actionlog.md"]}}"#,
    );
    let p = start(&kit);
    let m = act(
        &p,
        1,
        "default",
        Some("note:log/me.actionlog.md"),
        json!({}),
    );
    let PluginMsg::Prompt { steps, .. } = &m[0] else {
        panic!("{m:?}")
    };
    assert_eq!(steps[0].label, "What happened? #tags");
    let m = act(
        &p,
        2,
        "note-add",
        Some("note:log/me.actionlog.md"),
        json!({steps[0].name.clone(): "ran"}),
    );
    assert_eq!(toast(&m), "Added to log/me.actionlog.md");
    assert!(kit.gh.file("log/me.actionlog.md").unwrap().contains("ran"));
    p.close();
}

#[test]
fn actions_sync_now_needs_a_login() {
    let kit = Kit::new();
    let p = start(&kit);
    let m = act(&p, 1, "sync-now", None, json!({}));
    assert_eq!(toast(&m), "Synced with GitHub");
    p.close();
    let mut kit = Kit::new();
    kit.env.token = None;
    let p = start(&kit);
    let m = act(&p, 2, "sync-now", None, json!({}));
    assert_eq!(toast(&m), "Nothing to sync — log in first");
    p.close();
}
