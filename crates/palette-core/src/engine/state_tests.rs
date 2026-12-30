//! Engine cases ported from REF `command-palette.test.ts` (names follow its `describe`/`it`).
//! Not ported (DOM or kaihuman-specific, covered elsewhere): placement/styles, mouse, scrollIntoView,
//! repo search (kh `children`), bookmark loading notes, editor (T3.3), ask/capture debounce (kh main
//! modes), settings engines/assistants (T2.1 modes).

use std::sync::{Arc, Mutex};

use super::*;

type Held = Arc<Mutex<Vec<(Query, Sink)>>>;
use crate::model::{Key, Mods};
use crate::proto::{Choice, ItemAction, LinkEntry};

type Log = Arc<Mutex<Vec<String>>>;

/// A scripted mode: items filtered by nothing (the engine ranks); actions answer from `on_action`.
struct Fake {
    meta: ModeMeta,
    items: Vec<Item>,
    children: Vec<Item>,
    log: Log,
    on_action: fn(&ActionReq, &Sink),
    /// Answer queries later (stale tests): keep the sinks.
    hold: Option<Held>,
}

fn meta(id: &str, prefix: &str, title: &str) -> ModeMeta {
    ModeMeta {
        id: id.into(),
        prefix: prefix.into(),
        title: title.into(),
        placeholder: format!("Search {title}"),
        recents: true,
        ..ModeMeta::default()
    }
}

fn done(_: &ActionReq, s: &Sink) {
    s.done(Some("Done".into()));
}

impl Fake {
    fn new(meta: ModeMeta, items: Vec<Item>, log: &Log) -> Fake {
        Fake {
            meta,
            items,
            children: Vec::new(),
            log: log.clone(),
            on_action: done,
            hold: None,
        }
    }
}

impl Mode for Fake {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }
    fn query(&mut self, q: &Query, sink: Sink) {
        self.log.lock().unwrap().push(format!(
            "query {} {:?}{}{}",
            self.meta.id,
            q.text,
            if q.submit { " submit" } else { "" },
            if q.main { " main" } else { "" }
        ));
        if let Some(h) = &self.hold {
            h.lock().unwrap().push((q.clone(), sink));
            return;
        }
        if self.meta.submit && !q.submit {
            if self.meta.history && q.text.is_empty() {
                return sink.items(vec![Item::new("h1", "earlier query")]);
            }
            return sink.items(vec![]);
        }
        if self.meta.submit {
            return sink.items(vec![Item {
                copy: Some(format!("answer {}", q.text)),
                ..Item::new("ans", format!("answer {}", q.text))
            }]);
        }
        sink.items(self.items.clone());
    }
    fn children(&mut self, item: &str, sink: Sink) {
        self.log
            .lock()
            .unwrap()
            .push(format!("children {} {item}", self.meta.id));
        sink.items(self.children.clone());
    }
    fn action(&mut self, a: &ActionReq, sink: Sink) {
        self.log.lock().unwrap().push(format!(
            "action {} {} {:?} {:?}",
            self.meta.id, a.action, a.item, a.inputs
        ));
        (self.on_action)(a, &sink);
    }
}

fn it(id: &str, title: &str) -> Item {
    Item::new(id, title)
}

fn url(id: &str, title: &str) -> Item {
    Item {
        url: Some(format!("https://{id}.example")),
        ..it(id, title)
    }
}

fn copy(id: &str, title: &str) -> Item {
    Item {
        copy: Some(title.to_string()),
        ..it(id, title)
    }
}

struct T {
    e: Engine,
    log: Log,
}

impl T {
    fn new(modes: Vec<Fake>) -> T {
        let log = modes.first().map(|m| m.log.clone()).unwrap_or_default();
        let boxed: Vec<Box<dyn Mode>> = modes
            .into_iter()
            .map(|m| Box::new(m) as Box<dyn Mode>)
            .collect();
        let mut e = Engine::new(boxed, None);
        e.show();
        T { e, log }
    }
    fn typ(&mut self, s: &str) -> &mut Self {
        self.e.insert(s);
        self
    }
    fn key(&mut self, k: &str) -> &mut Self {
        self.e.key(k.parse().unwrap());
        self
    }
    fn titles(&self) -> Vec<String> {
        self.e
            .model()
            .rows
            .iter()
            .map(|r| r.title.clone())
            .collect()
    }
    fn sections(&self) -> Vec<String> {
        self.e
            .model()
            .rows
            .iter()
            .filter_map(|r| r.section.clone())
            .collect()
    }
    fn selected(&self) -> String {
        let m = self.e.model();
        m.rows[m.selected.unwrap()].title.clone()
    }
    fn log(&self) -> Vec<String> {
        std::mem::take(&mut *self.log.lock().unwrap())
    }
    fn out(&mut self) -> Vec<Out> {
        self.e.take_out()
    }
}

fn kh(log: &Log) -> Fake {
    // a main plugin mode like kaihuman bookmarks
    let mut m = meta("kh.bookmarks", "b", "Bookmarks");
    m.main = true;
    Fake::new(
        m,
        vec![
            url("docs", "Docs"),
            url("mail", "Mail"),
            url("cal", "Calendar"),
        ],
        log,
    )
}

fn prompts(log: &Log) -> Fake {
    let mut f = Fake::new(
        meta("kh.prompts", "p", "Prompts"),
        vec![
            copy("commit", "Commit message"),
            copy("review", "Review"),
            Item {
                children: true,
                ..it("repo", "magic repo")
            },
        ],
        log,
    );
    f.children = vec![url("issues", "Issues"), url("pulls", "Pull requests")];
    f
}

fn pk(s: &str) -> PaletteKey {
    s.parse().unwrap()
}

#[test]
fn engine_toggle_starts_on_main_and_esc_hides() {
    let log = Log::default();
    let mut t = T::new(vec![kh(&log)]);
    assert!(t.e.is_open());
    assert_eq!(t.titles(), ["Docs", "Mail", "Calendar"]);
    assert_eq!(t.sections(), ["Bookmarks"]);
    assert_eq!(t.log(), ["query kh.bookmarks \"\" main"]);
    t.key("esc");
    assert_eq!(t.out(), [Out::Hide]);
    assert!(!t.e.is_open());
}

#[test]
fn engine_bookmark_search_filters_and_enter_opens_records_hides() {
    let log = Log::default();
    let mut t = T::new(vec![kh(&log)]);
    t.typ("ma");
    assert_eq!(t.titles()[0], "Mail");
    assert_eq!(t.e.model().rows[0].matched, vec![0, 1]);
    t.key("enter");
    assert_eq!(
        t.out(),
        [
            Out::Effect {
                mode: "kh.bookmarks".into(),
                rid: None,
                effect: Effect::OpenUrl {
                    url: "https://mail.example".into()
                }
            },
            Out::Hide
        ]
    );
    // recorded: listed first under Recent next time
    t.e.show();
    assert_eq!(t.sections()[0], "Recent");
    assert_eq!(t.titles()[0], "Mail");
    // a recent with a url opens it
    t.key("enter");
    assert!(
        matches!(&t.out()[0], Out::Effect { effect: Effect::OpenUrl { url }, .. } if url == "https://mail.example")
    );
}

#[test]
fn engine_up_down_wrap() {
    let log = Log::default();
    let mut t = T::new(vec![kh(&log)]);
    assert_eq!(t.selected(), "Docs");
    t.key("up");
    assert_eq!(t.selected(), "Calendar");
    t.key("down");
    assert_eq!(t.selected(), "Docs");
    t.key("down").key("down");
    assert_eq!(t.selected(), "Calendar");
}

#[test]
fn engine_prefix_modes_enter_filter_leave() {
    let log = Log::default();
    let mut t = T::new(vec![kh(&log), prompts(&log)]);
    t.log();
    t.typ(">p");
    let m = t.e.model();
    assert_eq!(m.input.prefix, "p");
    assert_eq!(m.input.text, "");
    assert_eq!(m.status.as_deref(), Some("Prompts"));
    assert_eq!(m.input.placeholder, "Search Prompts");
    assert_eq!(t.titles(), ["Commit message", "Review", "magic repo"]);
    // drops the space typed right after the prefix
    t.typ(" ");
    assert_eq!(t.e.text(), "");
    t.typ("rev");
    assert_eq!(t.titles(), ["Review"]);
    // Backspace on empty leaves and gives the prefix back
    t.key("ctrl+backspace");
    assert_eq!(t.e.text(), "");
    t.key("backspace");
    assert_eq!(t.e.model().input.prefix, "");
    assert_eq!(t.e.text(), ">p");
    // typing a space enters again
    t.typ(" x");
    assert_eq!(t.e.model().input.prefix, "p");
    assert_eq!(t.e.text(), "x");
    // Esc: mode → top, top → hide
    t.key("esc");
    assert_eq!(t.e.model().input.prefix, "");
    assert_eq!(t.e.text(), "");
    assert!(t.e.is_open());
}

#[test]
fn engine_keeps_what_follows_the_prefix_as_the_query() {
    let log = Log::default();
    let mut t = T::new(vec![prompts(&log)]);
    t.e.set_text(">p  review");
    assert_eq!(t.e.text(), "review");
    assert_eq!(t.titles(), ["Review"]);
}

#[test]
fn engine_unknown_prefix_or_url_is_text() {
    let log = Log::default();
    let mut t = T::new(vec![prompts(&log)]);
    for s in [">x", ">prompt", "https://x.y"] {
        t.e.set_text(s);
        assert_eq!(t.e.model().input.prefix, "", "{s}");
    }
}

#[test]
fn engine_copy_chosen_entry_and_close() {
    let log = Log::default();
    let mut t = T::new(vec![prompts(&log)]);
    t.typ(">p").typ("commit");
    t.key("enter");
    assert_eq!(
        t.out(),
        [
            Out::Effect {
                mode: "kh.prompts".into(),
                rid: None,
                effect: Effect::Copy {
                    text: "Commit message".into(),
                    keep: false,
                    secret: false
                }
            },
            Out::Hide
        ]
    );
    // remembered in the mode: listed first under Recent next time
    t.e.show();
    t.typ(">p");
    assert_eq!(t.titles()[0], "Commit message");
    assert_eq!(t.sections(), ["Recent", "Prompts"]);
    assert_eq!(t.e.recents().mode("kh.prompts"), ["commit"]);
}

#[test]
fn engine_children_tab_and_back_out() {
    let log = Log::default();
    let mut t = T::new(vec![prompts(&log)]);
    t.typ(">p").typ("repo");
    t.log();
    t.key("tab");
    assert_eq!(t.log(), ["children kh.prompts repo"]);
    assert_eq!(t.titles(), ["Issues", "Pull requests"]);
    let m = t.e.model();
    assert_eq!(m.status.as_deref(), Some("Prompts › magic repo"));
    assert_eq!(m.input.placeholder, "Search magic repo…");
    t.typ("pull");
    assert_eq!(t.titles(), ["Pull requests"]);
    t.key("esc");
    assert_eq!(t.e.model().status.as_deref(), Some("Prompts"));
    assert_eq!(t.titles(), ["Commit message", "Review", "magic repo"]);
    // Right at the end opens children too; Backspace on empty in children goes back
    t.typ("repo").key("right");
    assert_eq!(t.titles(), ["Issues", "Pull requests"]);
    t.key("backspace");
    assert_eq!(t.e.model().status.as_deref(), Some("Prompts"));
    assert_eq!(t.e.model().input.prefix, "p");
    // Right mid-text moves the cursor instead
    t.typ("ab").key("left").key("right");
    assert_eq!(t.e.model().input.cursor, 2);
}

#[test]
fn engine_children_from_main_return_to_main() {
    let log = Log::default();
    let mut p = prompts(&log);
    p.meta.main = true;
    let mut t = T::new(vec![p]);
    t.typ("repo").key("tab");
    assert_eq!(t.titles(), ["Issues", "Pull requests"]);
    t.key("esc");
    assert_eq!(t.e.model().status, None);
    assert_eq!(t.e.model().input.prefix, "");
}

#[test]
fn engine_submit_mode_only_on_enter_then_enter_chooses() {
    let log = Log::default();
    let mut m = meta("translate", "t", "Translate");
    m.submit = true;
    let mut t = T::new(vec![Fake::new(m, vec![], &log)]);
    t.typ(">t");
    t.log();
    t.typ("hallo");
    assert!(t.log().is_empty(), "no query while typing");
    // parity G4: the unsubmitted text says Enter is needed (a note, not a choosable row)
    assert_eq!(t.titles(), ["⏎ Translate"]);
    assert!(t.e.model().rows[0].note);
    t.key("enter");
    assert_eq!(t.log(), ["query translate \"hallo\" submit"]);
    assert_eq!(t.titles(), ["answer hallo"]);
    t.key("enter");
    assert!(
        matches!(&t.out()[0], Out::Effect { effect: Effect::Copy { text, .. }, .. } if text == "answer hallo")
    );
}

#[test]
fn engine_submit_offer_in_main_switches_and_submits() {
    let log = Log::default();
    let mut m = meta("translate", "t", "Translate");
    m.submit = true;
    let mut t = T::new(vec![kh(&log), Fake::new(m, vec![], &log)]);
    t.typ("guten morgen");
    assert_eq!(t.titles(), ["Translate “guten morgen”"]);
    assert_eq!(
        t.e.model().rows[0].subtitle.as_deref(),
        Some("or type >t first")
    );
    t.log();
    t.key("enter");
    assert_eq!(t.log(), ["query translate \"guten morgen\" submit"]);
    assert_eq!(t.e.model().input.prefix, "t");
    assert_eq!(t.titles(), ["answer guten morgen"]);
}

#[test]
fn engine_submit_history_on_empty() {
    let log = Log::default();
    let mut m = meta("translate", "t", "Translate");
    m.submit = true;
    m.history = true;
    let mut t = T::new(vec![Fake::new(m, vec![], &log)]);
    t.typ(">t");
    assert_eq!(t.titles(), ["earlier query"]);
    t.typ("x");
    assert_eq!(t.titles(), ["⏎ Translate"]);
    // does not submit an empty input
    t.key("backspace");
    t.log();
    t.key("enter");
    assert!(t.log().iter().all(|l| !l.contains("submit")));
}

#[test]
fn engine_drops_a_stale_answer() {
    let log = Log::default();
    let held = Arc::new(Mutex::new(Vec::new()));
    let mut f = Fake::new(meta("slow", "s", "Slow"), vec![], &log);
    f.hold = Some(held.clone());
    let mut t = T::new(vec![f]);
    t.typ(">s").typ("a");
    t.typ("b");
    let q: Vec<(Query, Sink)> = std::mem::take(&mut *held.lock().unwrap());
    assert_eq!(q.len(), 3); // "", "a", "ab"
    // the "a" answer lands late: dropped
    q[1].1.items(vec![it("old", "old answer")]);
    t.e.pump();
    assert!(t.titles().is_empty());
    q[2].1.items(vec![it("new", "new answer ab")]);
    t.e.pump();
    assert_eq!(t.titles(), ["new answer ab"]);
}

#[test]
fn engine_more_then_terminal_items() {
    let log = Log::default();
    let held = Arc::new(Mutex::new(Vec::new()));
    let mut f = Fake::new(meta("slow", "s", "Slow"), vec![], &log);
    f.hold = Some(held.clone());
    let mut t = T::new(vec![f]);
    t.typ(">s");
    let (_, sink) = held.lock().unwrap().pop().unwrap();
    sink.more(vec![it("a", "A")], true);
    t.e.pump();
    assert_eq!(t.titles(), ["A"]);
    assert_eq!(t.e.pending(), 1);
    sink.more(vec![it("b", "B")], false);
    sink.items(vec![]);
    t.e.pump();
    assert!(t.titles().is_empty() || t.titles() == ["No matches."]);
    // The "No matches" note is marked for the empty state.
    let m = t.e.model();
    assert!(m.rows.iter().all(|r| r.note == (r.title == "No matches.")));
    assert_eq!(t.e.pending(), 0);
}

fn prompt_action(a: &ActionReq, s: &Sink) {
    if a.inputs.is_empty() {
        s.prompt(
            "New bookmark…",
            "add",
            a.item.clone(),
            vec![
                PromptStep {
                    name: "url".into(),
                    label: "URL".into(),
                    kind: StepKind::Text,
                    placeholder: None,
                    value: Some("https://pre".into()),
                    choices: vec![],
                    word: None,
                },
                PromptStep {
                    name: "token".into(),
                    label: "Token".into(),
                    kind: StepKind::Masked,
                    placeholder: None,
                    value: None,
                    choices: vec![],
                    word: None,
                },
                PromptStep {
                    name: "where".into(),
                    label: "Where".into(),
                    kind: StepKind::Choice,
                    placeholder: None,
                    value: None,
                    choices: vec![
                        Choice {
                            id: "top".into(),
                            title: "Top".into(),
                        },
                        Choice {
                            id: "end".into(),
                            title: "End".into(),
                        },
                    ],
                    word: None,
                },
                PromptStep {
                    name: "ok".into(),
                    label: "Confirm".into(),
                    kind: StepKind::Confirm,
                    placeholder: None,
                    value: None,
                    choices: vec![],
                    word: Some("yes".into()),
                },
            ],
        );
    } else {
        s.done(Some(format!("added {}", a.inputs["url"])));
    }
}

fn with_actions(log: &Log) -> T {
    let mut f = Fake::new(meta("kh.actions", "", "kaihuman"), vec![], log);
    f.on_action = prompt_action;
    let mut t = T::new(vec![f]);
    t.e.set_actions(vec![
        GlobalAction {
            mode: "kh.actions".into(),
            id: "new-bookmark".into(),
            title: "New bookmark…".into(),
            subtitle: Some("Adds one".into()),
        },
        GlobalAction {
            mode: "kh.actions".into(),
            id: "sync".into(),
            title: "Sync now".into(),
            subtitle: None,
        },
    ]);
    t
}

#[test]
fn engine_prompt_walk_masked_choice_confirm() {
    let log = Log::default();
    let mut t = with_actions(&log);
    assert_eq!(t.titles(), ["New bookmark…", "Sync now"]);
    assert_eq!(t.sections(), ["Actions"]);
    t.key("enter");
    // first field, prefilled, says where it is
    let m = t.e.model();
    assert_eq!(m.input.text, "https://pre");
    assert_eq!(m.status.as_deref(), Some("New bookmark · URL (1/4)"));
    assert!(matches!(m.view, View::Prompt(ref p) if p.step == 0 && p.steps == 4));
    // replace the prefill outright, Enter moves on carrying it
    t.e.set_text("https://x");
    t.key("enter");
    let m = t.e.model();
    assert!(m.input.masked);
    assert_eq!(m.input.text, "");
    assert_eq!(
        m.status.as_deref(),
        Some("New bookmark · Token (2/4) — https://x")
    );
    t.typ("s3cret");
    // masked: no highlight, not listed among answers so far
    t.key("enter");
    let m = t.e.model();
    assert_eq!(
        m.status.as_deref(),
        Some("New bookmark · Where (3/4) — https://x")
    );
    assert_eq!(t.titles(), ["Top", "End"]);
    // Esc walks back a field, restoring what was typed there
    t.key("esc");
    assert_eq!(t.e.text(), "s3cret");
    t.key("enter");
    t.typ("en");
    assert_eq!(t.titles(), ["End"]);
    t.key("enter");
    // confirm needs the word
    t.typ("no").key("enter");
    assert!(
        matches!(t.e.model().view, View::Prompt(ref p) if p.error.as_deref() == Some("Type “yes” to confirm"))
    );
    t.e.set_text("yes");
    t.log();
    t.key("enter");
    let l = t.log();
    assert_eq!(l.len(), 1);
    assert!(
        l[0].contains(r#""ok": "yes""#)
            && l[0].contains(r#""token": "s3cret""#)
            && l[0].contains(r#""url": "https://x""#)
            && l[0].contains(r#""where": "end""#),
        "{l:?}"
    );
    // done with toast: stays open, shows it
    let m = t.e.model();
    assert_eq!(m.view, View::List);
    assert_eq!(m.toast.unwrap().text, "added https://x");
    assert!(t.e.is_open());
}

#[test]
fn engine_prompt_esc_on_first_field_cancels() {
    let log = Log::default();
    let mut t = with_actions(&log);
    t.key("enter");
    t.key("esc");
    assert_eq!(t.e.model().view, View::List);
    assert_eq!(t.e.text(), "");
    assert!(t.e.is_open());
}

#[test]
fn engine_actions_recent_replay_by_id() {
    let log = Log::default();
    let mut t = with_actions(&log);
    t.typ("sync");
    assert_eq!(t.titles(), ["Sync now"]);
    t.log();
    t.key("enter");
    assert_eq!(t.log(), ["action kh.actions sync None {}"]);
    t.e.show();
    assert_eq!(t.titles()[0], "Sync now");
    assert_eq!(t.sections()[0], "Recent");
    t.log();
    t.key("enter");
    assert_eq!(t.log(), ["action kh.actions sync None {}"]);
    // recorded action that no longer exists
    t.e.set_actions(vec![]);
    t.e.remove_mode("kh.actions");
    t.e.show();
    t.key("enter");
    assert_eq!(
        t.e.model().toast.unwrap().text,
        "That action is no longer available"
    );
}

fn failing(a: &ActionReq, s: &Sink) {
    let _ = a;
    s.error("boom");
}

#[test]
fn engine_rejected_action_shows_error() {
    let log = Log::default();
    let mut f = Fake::new(meta("kh.actions", "", "kaihuman"), vec![], &log);
    f.on_action = failing;
    let mut t = T::new(vec![f]);
    t.e.set_actions(vec![GlobalAction {
        mode: "kh.actions".into(),
        id: "x".into(),
        title: "X".into(),
        subtitle: None,
    }]);
    t.key("enter");
    let toast = t.e.model().toast.unwrap();
    assert_eq!((toast.text.as_str(), toast.tone), ("boom", Tone::Bad));
}

fn choices(a: &ActionReq, s: &Sink) {
    match a.item.as_deref() {
        Some("cmd") => s.items(vec![copy("c1", "git commit -m x"), it("run", "Run it")]),
        _ => s.done(None),
    }
}

#[test]
fn engine_action_ending_in_choices() {
    let log = Log::default();
    let mut f = Fake::new(
        meta("kh.cmd", "x", "Commands"),
        vec![it("cmd", "Commit")],
        &log,
    );
    f.on_action = choices;
    let mut t = T::new(vec![f]);
    t.typ(">x").key("enter");
    assert_eq!(t.titles(), ["git commit -m x", "Run it"]);
    assert_eq!(t.e.model().status.as_deref(), Some("Commit"));
    assert_eq!(t.e.model().input.prefix, "");
    // Backspace gives no prefix back; Esc leaves
    t.key("backspace");
    assert_eq!(t.e.text(), "");
    assert_eq!(t.e.model().input.prefix, "");
    t.typ(">x").key("enter").key("down").key("enter");
    // done without toast: hide
    assert_eq!(t.out(), [Out::Hide]);
}

#[test]
fn engine_item_action_shortcut() {
    let log = Log::default();
    let mut f = Fake::new(
        meta("kh.dumps", "d", "Dumps"),
        vec![Item {
            actions: vec![ItemAction {
                id: "copy-all".into(),
                title: "Copy".into(),
                key: Some("Ctrl+Enter".into()),
                ..ItemAction::default()
            }],
            ..it("d1", "Dump one")
        }],
        &log,
    );
    f.on_action = done;
    let mut t = T::new(vec![f]);
    t.typ(">d");
    t.log();
    assert!(t.e.key(pk("ctrl+enter")));
    // a toast re-queries the list (the action may have changed it)
    assert_eq!(
        t.log(),
        [
            "action kh.dumps copy-all Some(\"d1\") {}",
            "query kh.dumps \"\""
        ]
    );
    assert!(!t.e.key(pk("ctrl+q")));
}

#[test]
fn engine_detail_view_and_esc() {
    fn det(_: &ActionReq, s: &Sink) {
        s.detail("Usage", "# hi", DetailFormat::Md);
    }
    let log = Log::default();
    let mut f = Fake::new(meta("u", "u", "Usage"), vec![it("x", "Show")], &log);
    f.on_action = det;
    let mut t = T::new(vec![f]);
    t.typ(">u").key("enter");
    assert!(matches!(t.e.model().view, View::Detail(ref d) if d.text == "# hi"));
    t.typ("ignored");
    t.key("esc");
    assert_eq!(t.e.model().view, View::List);
    assert_eq!(t.e.model().input.prefix, "u");
}

#[test]
fn engine_help_lists_prefixes_topics_actions() {
    let log = Log::default();
    let mut t = T::new(vec![kh(&log), prompts(&log)]);
    t.e.set_actions(vec![GlobalAction {
        mode: "kh.bookmarks".into(),
        id: "sync".into(),
        title: "Sync now".into(),
        subtitle: None,
    }]);
    t.typ("?");
    let m = t.e.model();
    assert_eq!(m.input.prefix, "?");
    assert_eq!(
        t.sections(),
        [
            help::SECTION_PREFIXES,
            help::SECTION_TOPICS,
            help::SECTION_ACTIONS
        ]
    );
    assert_eq!(t.titles()[..2], [">b  Bookmarks", ">p  Prompts"]);
    // filters, keeping sections
    t.typ("prompt");
    assert_eq!(t.titles(), [">p  Prompts"]);
    // A help topic is a row, not the empty-state note.
    assert!(!t.e.model().rows[0].note);
    // switches to the chosen prefix
    t.key("enter");
    assert_eq!(t.e.model().input.prefix, "p");
    // gives ? back on Backspace
    t.key("esc").typ("?").key("backspace");
    assert_eq!(t.e.text(), "?");
    assert_eq!(t.e.model().input.prefix, "");
    // only a prefix at the start
    t.e.set_text("a?");
    assert_eq!(t.e.model().input.prefix, "");
}

#[test]
fn engine_help_runs_an_action() {
    let log = Log::default();
    let mut t = with_actions(&log);
    t.typ("?sync");
    assert_eq!(t.titles(), ["Sync now"]);
    t.log();
    t.key("enter");
    assert_eq!(t.log(), ["action kh.actions sync None {}"]);
}

fn links(tools: &[(&str, &str)]) -> Links {
    Links {
        engines: vec![LinkEntry {
            name: "Google".into(),
            prefix: None,
            url: "https://google.com/search?q={query}".into(),
            params: vec![],
            description: None,
        }],
        assistants: vec![],
        tools: tools
            .iter()
            .map(|(p, n)| LinkEntry {
                name: n.to_string(),
                prefix: Some(p.to_string()),
                url: "https://x/{query}".into(),
                params: vec![],
                description: None,
            })
            .collect(),
    }
}

#[test]
fn engine_tool_prefixes_route_to_tools_mode() {
    let log = Log::default();
    let tools = Fake::new(
        meta("tools", "", "Link tools"),
        vec![url("t", "Tool link")],
        &log,
    );
    let mut t = T::new(vec![tools, prompts(&log)]);
    // `p` claimed by a mode: left out; `l` waits for a space while `le` exists
    t.e.set_links(&links(&[
        ("i", "IMDb"),
        ("p", "Clash"),
        ("l", "L"),
        ("le", "Le"),
    ]));
    // `>l` enters at once although `>le` exists; a word char goes on to `>le`
    t.typ(">l");
    assert_eq!(t.e.model().input.prefix, "l");
    assert_eq!(t.e.model().status.as_deref(), Some("L"));
    assert_eq!(t.log().last().unwrap(), "query tools \"l \"");
    t.typ("e");
    assert_eq!(t.e.model().input.prefix, "le");
    assert_eq!(t.e.text(), "");
    t.key("esc").typ(">l").typ("x");
    assert_eq!(t.e.model().input.prefix, "");
    assert_eq!(t.e.text(), ">lx");
    t.e.set_text("");
    t.typ(">l");
    t.log();
    t.typ(" term");
    assert_eq!(t.e.model().input.prefix, "l");
    assert_eq!(t.e.model().status.as_deref(), Some("L"));
    assert_eq!(t.log().last().unwrap(), "query tools \"l term\"");
    t.key("esc").typ(">p");
    assert_eq!(t.e.model().status.as_deref(), Some("Prompts"));
    t.key("esc").typ("?");
    let titles = t.titles();
    assert!(titles.contains(&">i  IMDb".to_string()), "{titles:?}");
    assert!(!titles.contains(&">p  Clash".to_string()));
    assert!(titles.iter().any(|x| x == "Search the web"));
}

#[test]
fn engine_main_order_recent_main_actions_convert_search() {
    let log = Log::default();
    let mut conv = meta("convert", "k", "Convert");
    conv.main = true;
    let mut web = meta("search", "", "Web");
    web.main = true;
    let t_modes = vec![
        Fake::new(web, vec![it("g", "Search Google for x")], &log),
        Fake::new(conv, vec![it("c", "x = 1")], &log),
        kh(&log),
    ];
    let mut t = T::new(t_modes);
    t.e.set_actions(vec![GlobalAction {
        mode: "kh.bookmarks".into(),
        id: "a".into(),
        title: "Action".into(),
        subtitle: None,
    }]);
    assert_eq!(t.sections(), ["Bookmarks", "Actions", "Convert", "Web"]);
    // score-less items not matching are dropped; plugin items with score kept
    t.typ("zzz");
    assert!(t.titles().is_empty());
}

#[test]
fn engine_error_row_tone_bad() {
    struct Bad(ModeMeta);
    impl Mode for Bad {
        fn meta(&self) -> &ModeMeta {
            &self.0
        }
        fn query(&mut self, _q: &Query, sink: Sink) {
            sink.error("plugin x is not answering");
        }
    }
    let mut e = Engine::new(vec![Box::new(Bad(meta("x", "x", "X")))], None);
    e.show();
    e.insert(">x");
    let m = e.model();
    assert_eq!(m.rows[0].title, "plugin x is not answering");
    assert_eq!(m.rows[0].tone, Some(Tone::Bad));
}

#[test]
fn engine_window_50_rows_over_500() {
    let log = Log::default();
    let items: Vec<Item> = (0..600)
        .map(|i| it(&i.to_string(), &format!("row {i}")))
        .collect();
    let mut t = T::new(vec![Fake::new(meta("big", "g", "Big"), items, &log)]);
    t.typ(">g");
    assert_eq!(t.e.all_rows().len(), 500);
    let m = t.e.model();
    assert_eq!(m.rows.len(), 50);
    t.key("up");
    let m = t.e.model();
    assert_eq!(m.rows.len(), 50);
    assert_eq!(m.rows[m.selected.unwrap()].title, "row 499");
    assert_eq!(m.rows[0].section.as_deref(), Some("Big"));
    t.key("pagedown");
    assert_eq!(t.selected(), "row 499");
    t.key("down");
    assert_eq!(t.selected(), "row 0");
}

#[test]
fn engine_effects_from_modes() {
    fn eff(_: &ActionReq, s: &Sink) {
        s.effect(Effect::SetQuery { text: ">p".into() });
        s.effect(Effect::Notify {
            title: "t".into(),
            body: "b".into(),
        });
        s.done(Some("ok".into()));
    }
    let log = Log::default();
    let mut f = Fake::new(meta("a", "a", "A"), vec![it("x", "X")], &log);
    f.on_action = eff;
    let mut t = T::new(vec![f, prompts(&log)]);
    t.typ(">a").key("enter");
    assert_eq!(t.e.model().input.prefix, "a"); // set_query only applies at the top level
    assert!(matches!(
        &t.out()[..],
        [Out::Effect {
            effect: Effect::Notify { .. },
            ..
        }]
    ));
}

#[test]
fn engine_debounce_waits_for_deadline() {
    let log = Log::default();
    let mut m = meta("kh.slow", "q", "Slow");
    m.debounce_ms = 200;
    let mut t = T::new(vec![Fake::new(m, vec![it("a", "alpha")], &log)]);
    t.typ(">q");
    t.log();
    t.typ("al");
    assert!(t.log().is_empty());
    let d = t.e.next_deadline().unwrap();
    t.e.poll_at(d);
    assert_eq!(t.log(), ["query kh.slow \"al\""]);
    assert_eq!(t.titles(), ["alpha"]);
    assert!(t.e.settle(Duration::from_millis(100)));
}

#[test]
fn engine_text_editing_keys() {
    let mut e = Engine::new(vec![], None);
    e.show();
    e.insert("héllo wörld");
    e.key(PaletteKey::plain(Key::Home));
    e.key(PaletteKey::plain(Key::Delete));
    assert_eq!(e.text(), "éllo wörld");
    e.key(PaletteKey::plain(Key::End));
    e.key(PaletteKey {
        key: Key::Backspace,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    assert_eq!(e.text(), "éllo ");
    e.key(PaletteKey::plain(Key::Left));
    e.insert("X");
    assert_eq!(e.text(), "élloX ");
    assert_eq!(e.model().input.cursor, 5);
}

// ----- review regressions -------------------------------------------------------------------

#[test]
fn engine_replaced_queries_do_not_leak_requests() {
    let log = Log::default();
    let held = Arc::new(Mutex::new(Vec::new()));
    let mut f = Fake::new(meta("slow", "s", "Slow"), vec![], &log);
    f.hold = Some(held.clone());
    let mut t = T::new(vec![f]);
    t.typ(">s").typ("a").typ("b");
    // the host drops the replaced queries' answers: only the newest is pending
    assert_eq!(t.e.pending(), 1);
    let (_, sink) = held.lock().unwrap().pop().unwrap();
    sink.items(vec![]);
    t.e.pump();
    assert_eq!(t.e.pending(), 0);
}

#[test]
fn engine_superseded_action_only_toasts() {
    let log = Log::default();
    let held: Arc<Mutex<Vec<Sink>>> = Arc::default();
    struct Slow(ModeMeta, Arc<Mutex<Vec<Sink>>>);
    impl Mode for Slow {
        fn meta(&self) -> &ModeMeta {
            &self.0
        }
        fn query(&mut self, _q: &Query, sink: Sink) {
            sink.items(vec![it("a", "A"), it("b", "B")]);
        }
        fn action(&mut self, _a: &ActionReq, sink: Sink) {
            self.1.lock().unwrap().push(sink);
        }
    }
    let _ = log;
    let mut e = Engine::new(
        vec![Box::new(Slow(meta("x", "x", "X"), held.clone()))],
        None,
    );
    e.show();
    e.insert(">x");
    e.key(pk("enter")); // action on A
    e.key(pk("down"));
    e.key(pk("enter")); // action on B supersedes
    let sinks: Vec<Sink> = held.lock().unwrap().drain(..).collect();
    sinks[0].items(vec![it("late", "late choice")]);
    e.pump();
    assert!(e.all_rows().iter().all(|r| r.title != "late choice"));
    sinks[0].done(Some("first done".into()));
    sinks[1].more(vec![it("c1", "one")], true);
    sinks[1].more(vec![it("c2", "two")], false);
    sinks[1].send(PluginMsg::Items {
        id: sinks[1].id(),
        items: vec![],
        more: false,
        replace: false,
        empty_text: None,
    });
    e.pump();
    let titles: Vec<String> = e.all_rows().into_iter().map(|r| r.title).collect();
    assert_eq!(titles, ["one", "two"], "chunks collected");
    assert_eq!(e.model().status.as_deref(), Some("B"));
}

#[test]
fn engine_remove_mode_with_debounce_pending() {
    let log = Log::default();
    let mut a = meta("a", "a", "A");
    a.main = true;
    a.debounce_ms = 100;
    let mut b = meta("b", "b", "B");
    b.main = true;
    b.debounce_ms = 100;
    let mut t = T::new(vec![
        Fake::new(a, vec![it("1", "one")], &log),
        Fake::new(b, vec![it("2", "two")], &log),
    ]);
    t.typ("o");
    t.e.remove_mode("a");
    t.e.poll_at(Instant::now() + Duration::from_secs(1));
    assert_eq!(t.titles(), ["two"]);
}

#[test]
fn engine_debounced_query_does_not_replace_choices() {
    let log = Log::default();
    let mut m = meta("kh.cmd", "x", "Commands");
    m.debounce_ms = 100;
    let mut f = Fake::new(m, vec![it("cmd", "Commit")], &log);
    f.on_action = choices;
    let mut t = T::new(vec![f]);
    t.typ(">x");
    t.e.poll_at(Instant::now() + Duration::from_secs(1));
    t.typ("c"); // schedules a query
    t.key("enter"); // choices before the deadline
    t.e.poll_at(Instant::now() + Duration::from_secs(1));
    assert_eq!(t.titles(), ["git commit -m x", "Run it"]);
}

#[test]
fn engine_back_from_children_resubmits() {
    let log = Log::default();
    struct Sub(ModeMeta);
    impl Mode for Sub {
        fn meta(&self) -> &ModeMeta {
            &self.0
        }
        fn query(&mut self, q: &Query, sink: Sink) {
            if !q.submit {
                return sink.items(vec![]);
            }
            sink.items(vec![Item {
                children: true,
                ..it("r", &format!("result {}", q.text))
            }]);
        }
        fn children(&mut self, _item: &str, sink: Sink) {
            sink.items(vec![it("c", "child")]);
        }
    }
    let _ = log;
    let mut m = meta("files", "o", "Files");
    m.submit = true;
    let mut e = Engine::new(vec![Box::new(Sub(m))], None);
    e.show();
    e.insert(">o");
    e.insert("cat");
    e.key(pk("enter"));
    e.key(pk("tab"));
    assert_eq!(e.all_rows()[0].title, "child");
    e.key(pk("esc"));
    assert_eq!(e.text(), "cat");
    assert_eq!(e.all_rows()[0].title, "result cat");
}

#[test]
fn engine_leading_space_in_mode_keeps_cursor() {
    let log = Log::default();
    let mut t = T::new(vec![prompts(&log)]);
    t.typ(">p").typ("abc").key("home").typ(" ");
    assert_eq!(t.e.text(), "abc");
    assert_eq!(t.e.model().input.cursor, 0);
}

#[test]
fn engine_handled_effect_with_rid_is_answered() {
    fn eff(_: &ActionReq, s: &Sink) {
        s.send(PluginMsg::Effect {
            rid: Some("r1".into()),
            effect: Effect::Refresh { mode: "a".into() },
        });
        s.done(Some("ok".into()));
    }
    let log = Log::default();
    let mut f = Fake::new(meta("a", "a", "A"), vec![it("x", "X")], &log);
    f.on_action = eff;
    let mut t = T::new(vec![f]);
    t.typ(">a").key("enter");
    assert!(t.out().contains(&Out::EffectResult {
        mode: "a".into(),
        rid: "r1".into()
    }));
}

#[test]
fn engine_async_refresh_keeps_the_selected_item() {
    // REF shifts the selection when late rows land above it; magic keeps the item itself
    // (moved by the user) wherever the refresh puts it, so rows never jump under the cursor.
    let log = Log::default();
    let held = Arc::new(Mutex::new(Vec::new()));
    let mut f = Fake::new(meta("slow", "s", "Slow"), vec![], &log);
    f.hold = Some(held.clone());
    let mut t = T::new(vec![f]);
    t.typ(">s");
    let (_, sink) = held.lock().unwrap().pop().unwrap();
    sink.more(vec![it("a", "A"), it("b", "B"), it("c", "C")], true);
    t.e.pump();
    assert_eq!(t.selected(), "A");
    t.key("down");
    assert_eq!(t.selected(), "B");
    sink.more(
        vec![it("z", "Z"), it("a", "A"), it("b", "B"), it("c", "C")],
        true,
    );
    t.e.pump();
    assert_eq!(t.selected(), "B");
    // the item went away: the index stays (clamped)
    sink.more(vec![it("a", "A"), it("c", "C")], true);
    t.e.pump();
    assert_eq!(t.selected(), "C");
    // untouched selection (top row) follows the best row
    t.key("up");
    assert_eq!(t.selected(), "A");
    sink.more(vec![it("y", "Y"), it("a", "A"), it("c", "C")], true);
    t.e.pump();
    assert_eq!(t.selected(), "Y");
}

#[test]
fn engine_click_chooses_the_visible_row() {
    // REF: mousedown on a row = choose(position); `row` counts from the drawn window's top.
    let log = Log::default();
    let mut t = T::new(vec![kh(&log)]);
    assert_eq!(t.titles(), ["Docs", "Mail", "Calendar"]);
    assert!(!t.e.click(99)); // past the rows: nothing
    assert!(t.out().is_empty());
    assert!(t.e.click(1));
    assert!(
        matches!(&t.out()[0], Out::Effect { effect: Effect::OpenUrl { url }, .. } if url.contains("mail"))
    );
}

#[test]
fn engine_loading_note_while_the_mode_query_runs() {
    // REF: status "Loading <mode>…" until the items land (666).
    let log = Log::default();
    let held = Arc::new(Mutex::new(Vec::new()));
    let mut f = Fake::new(meta("slow", "s", "Slow"), vec![], &log);
    f.hold = Some(held.clone());
    let mut t = T::new(vec![f]);
    t.typ(">s");
    let status = t.e.model().status.unwrap_or_default();
    assert!(status.ends_with("Loading…"), "{status}");
    let (_, sink) = held.lock().unwrap().pop().unwrap();
    sink.items(vec![it("a", "A")]);
    t.e.pump();
    let status = t.e.model().status.unwrap_or_default();
    assert!(!status.contains("Loading"), "{status}");
}

#[test]
fn engine_requery_append_answer_drops_placeholder_rows() {
    // kaihuman answers with `replace:false`: the rows kept from the earlier query are only a
    // placeholder, so the newest query's first answer replaces them (no stale rows on top).
    let log = Log::default();
    let held = Arc::new(Mutex::new(Vec::new()));
    let mut f = Fake::new(meta("slow", "s", "Slow"), vec![], &log);
    f.hold = Some(held.clone());
    let mut t = T::new(vec![f]);
    t.typ(">s").typ("p");
    let (_, sink) = held.lock().unwrap().pop().unwrap();
    sink.more(vec![it("old", "pal old row")], false);
    t.e.pump();
    assert_eq!(t.titles(), ["pal old row"]);
    t.typ("a").typ("l");
    let mut h = held.lock().unwrap();
    let (q, sink) = h.pop().unwrap();
    assert_eq!(q.text, "pal");
    let older: Vec<_> = h.drain(..).collect();
    drop(h);
    for (_, s) in &older {
        s.more(vec![it("mid", "pal mid row")], false);
    }
    sink.more(vec![it("new", "pal row")], false);
    t.e.pump();
    assert_eq!(
        t.titles(),
        ["pal row"],
        "older answers and placeholders dropped"
    );
    sink.more(vec![it("new2", "pal row 2")], false);
    t.e.pump();
    assert_eq!(t.titles(), ["pal row", "pal row 2"], "later chunks append");
}

#[test]
fn rebuild_keeping_follows_action_identity_not_index() {
    let log = Log::default();
    let mut t = with_actions(&log);
    t.key("down");
    assert_eq!(t.selected(), "Sync now");
    let keep = t.e.entries[t.e.selected].key();
    let mut acts = t.e.actions.clone();
    acts.reverse();
    t.e.actions = acts;
    t.e.rebuild_keeping(keep);
    assert_eq!(t.titles(), ["Sync now", "New bookmark…"]);
    assert_eq!(t.selected(), "Sync now");
}

#[test]
fn engine_main_requery_append_answer_drops_placeholder_rows() {
    // Same as the level case, for a `main` mode (kaihuman business offers).
    let log = Log::default();
    let held = Arc::new(Mutex::new(Vec::new()));
    let mut m = meta("biz", "j", "Business");
    m.main = true;
    let mut f = Fake::new(m, vec![], &log);
    f.hold = Some(held.clone());
    let mut t = T::new(vec![f]);
    t.typ("todo acme: draf");
    let (_, sink) = held.lock().unwrap().pop().unwrap();
    // Scored rows skip the local filter (plugin offers), so a stale one would stay visible.
    let scored = |id: &str, t: &str| Item {
        score: Some(1.0),
        ..it(id, t)
    };
    sink.more(vec![scored("old", "Add todo acme: draf")], false);
    sink.done(None);
    t.e.pump();
    assert!(t.titles().contains(&"Add todo acme: draf".to_string()));
    t.typ("t");
    let (q, sink) = held.lock().unwrap().pop().unwrap();
    assert_eq!(q.text, "todo acme: draft");
    sink.more(vec![scored("new", "Add todo acme: draft")], false);
    t.e.pump();
    let titles = t.titles();
    assert!(
        titles.contains(&"Add todo acme: draft".to_string()),
        "{titles:?}"
    );
    assert!(
        !titles.contains(&"Add todo acme: draf".to_string()),
        "{titles:?}"
    );
}

#[test]
fn open_kaihuman_usage_still_works() {
    let log = Log::default();
    let mut t = T::new(vec![
        kh(&log),
        Fake::new(meta("usage", "u", "Claude usage"), vec![], &log),
    ]);
    t.key("esc");
    assert!(!t.e.is_open());
    // The old view id maps to the moved mode: the palette opens inside it.
    assert!(t.e.open_mode("kaihuman.usage"));
    assert!(t.e.is_open());
    let m = t.e.model();
    assert_eq!(m.input.prefix, "u");
    assert_eq!(m.status.as_deref(), Some("Claude usage"));
    assert!(!t.e.open_mode("kaihuman.nope"));
}

/// Parity G5: a history row of a submit mode answers `set_query`; the text is submitted at once.
#[test]
fn engine_submit_history_row_submits_at_once() {
    let log = Log::default();
    let mut m = meta("translate", "t", "Translate");
    m.submit = true;
    m.history = true;
    let mut f = Fake::new(m, vec![], &log);
    f.on_action = |_, s| {
        s.effect(Effect::SetQuery {
            text: "earlier query".into(),
        });
        s.done(None);
    };
    let mut t = T::new(vec![f]);
    t.typ(">t");
    t.log();
    t.key("enter");
    assert!(
        t.log()
            .contains(&"query translate \"earlier query\" submit".to_string())
    );
    assert_eq!(t.titles(), ["answer earlier query"]);
    assert_eq!(t.e.model().input.text, "earlier query");
}

/// Parity G1: Ctrl+Left/Right move by words, Ctrl+Delete deletes the word after the cursor.
#[test]
fn engine_word_moves_and_ctrl_delete() {
    let log = Log::default();
    let mut t = T::new(vec![kh(&log)]);
    t.typ("foo bar baz");
    let cur = |t: &T| t.e.model().input.cursor;
    t.key("ctrl+left");
    assert_eq!(cur(&t), 8);
    t.key("ctrl+left");
    assert_eq!(cur(&t), 4);
    t.key("ctrl+right");
    assert_eq!(cur(&t), 7);
    t.key("ctrl+left").key("ctrl+delete");
    assert_eq!(t.e.model().input.text, "foo  baz");
    t.key("home").key("ctrl+right").key("ctrl+right");
    assert_eq!(cur(&t), 8);
    t.key("ctrl+right");
    assert_eq!(cur(&t), 8, "stays at the end");
}

/// Shift+Enter and a paste make lines only in a mode that wants them; Home and End stay in the line.
#[test]
fn engine_several_lines() {
    let log = Log::default();
    let mut free = meta("free", "f", "Free");
    free.multiline = true;
    let mut t = T::new(vec![kh(&log), Fake::new(free, vec![], &log)]);
    let text = |t: &T| t.e.model().input.text.clone();
    let cur = |t: &T| t.e.model().input.cursor;
    t.typ("a").key("shift+enter");
    t.e.insert("b\nc");
    assert_eq!(text(&t), "ab c", "the main search has one line");
    assert!(!t.e.model().input.multiline);
    t.e.set_text(">f one ");
    assert!(t.e.model().input.multiline);
    assert_eq!((text(&t).as_str(), cur(&t)), ("one ", 4), "the space stays");
    t.key("shift+enter");
    t.e.insert("two\r\nthree");
    assert_eq!(text(&t), "one \ntwo\nthree");
    t.e.set_cursor(6);
    t.key("home");
    assert_eq!(cur(&t), 5);
    t.key("end");
    assert_eq!(cur(&t), 8);
    t.e.set_cursor(99);
    assert_eq!(cur(&t), 14);
    assert!(
        log.lock()
            .unwrap()
            .last()
            .unwrap()
            .contains("one \\ntwo\\nthree")
    );
}

/// Tools fake like palette-base `tools`: one link row built from `"<prefix> <term>"`.
struct ToolsFake;

impl Mode for ToolsFake {
    fn meta(&self) -> &ModeMeta {
        static M: std::sync::OnceLock<ModeMeta> = std::sync::OnceLock::new();
        M.get_or_init(|| ModeMeta {
            recents: false,
            ..meta("tools", "", "Link tools")
        })
    }
    fn query(&mut self, q: &Query, sink: Sink) {
        let (p, term) = q.text.split_once(' ').unwrap_or((q.text.as_str(), ""));
        let term = term.trim();
        sink.items(vec![Item {
            url: Some(format!("https://x/{term}")),
            score: Some(0.0),
            ..Item::new(
                format!("tool:{p}:{term}"),
                if term.is_empty() {
                    "L".to_string()
                } else {
                    format!("L “{term}”")
                },
            )
        }]);
    }
}

/// Parity G2 (REF `rememberModeChoice` for link modes): an empty tool lists the links it
/// opened, under "Recent", newest first; Enter on one opens it at once.
#[test]
fn engine_tool_recents_listed_when_empty() {
    let log = Log::default();
    let boxed: Vec<Box<dyn Mode>> = vec![Box::new(ToolsFake), Box::new(kh(&log))];
    let mut e = Engine::new(boxed, None);
    e.set_links(&links(&[("l", "L")]));
    let mut t = T { e, log };
    for term in ["one", "two"] {
        t.e.show();
        t.typ(&format!(">l {term}")).key("enter");
        assert!(
            matches!(&t.out()[0], Out::Effect { effect: Effect::OpenUrl { url }, .. } if url.ends_with(term))
        );
    }
    t.e.show();
    t.typ(">l ");
    assert_eq!(t.titles(), ["L “two”", "L “one”", "L"]);
    assert_eq!(t.sections(), ["Recent", "L"]);
    t.key("down").key("enter");
    assert!(
        matches!(&t.out()[0], Out::Effect { effect: Effect::OpenUrl { url }, .. } if url == "https://x/one")
    );
    // typing hides them: only the row for what is typed
    t.e.show();
    t.typ(">l x");
    assert_eq!(t.titles(), ["L “x”"]);
}

#[test]
fn engine_shadowed_mode_prefix_lists_at_once() {
    let log = Log::default();
    let plugins = Fake::new(meta("plugins", "pl", "Plugins"), vec![], &log);
    let mut t = T::new(vec![prompts(&log), plugins]);
    // `>p` lists prompts although `>pl` exists; a space starts the filter
    t.typ(">p");
    assert_eq!(t.e.model().input.prefix, "p");
    assert!(t.titles().iter().any(|x| x == "Commit message"));
    t.typ("l");
    assert_eq!(t.e.model().input.prefix, "pl");
    t.key("esc").typ(">p").typ(" rev");
    assert_eq!(t.e.model().input.prefix, "p");
    assert_eq!(t.e.text(), "rev");
}
