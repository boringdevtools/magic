//! Lane A behaviour through the engine (plan palette-7 section 5).

use std::sync::{Arc, Mutex};

use super::super::*;
use crate::engine::frecency::{self, Pin};
use crate::model::Row;
use crate::proto::{Choice, ItemAction};
use crate::settings::Settings;

type Log = Arc<Mutex<Vec<String>>>;

struct Fake {
    meta: ModeMeta,
    items: Vec<Item>,
    log: Log,
    /// Action answer: a prompt with a choice step for action `pick`, else `done`.
    toast: bool,
}

impl Mode for Fake {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }
    fn query(&mut self, q: &Query, sink: Sink) {
        if self.meta.id == "search" {
            let items = ["google", "ddg"]
                .iter()
                .filter(|_| !q.text.is_empty())
                .map(|e| Item {
                    url: Some(format!("https://{e}/?q={}", q.text)),
                    score: Some(0.0),
                    ..Item::new(format!("web:{e}:{}", q.text), format!("Search {e}"))
                })
                .collect();
            return sink.items(items);
        }
        sink.items(self.items.clone());
    }
    fn action(&mut self, a: &ActionReq, sink: Sink) {
        self.log.lock().unwrap().push(format!(
            "action {} {} {:?} {:?}",
            self.meta.id, a.action, a.item, a.inputs
        ));
        if a.action == "pick" && a.inputs.is_empty() {
            return sink.send(PluginMsg::Prompt {
                id: sink_id(&sink),
                title: "Pick".into(),
                action: "pick".into(),
                item: a.item.clone(),
                steps: vec![PromptStep {
                    name: "which".into(),
                    label: "Which".into(),
                    kind: StepKind::Choice,
                    placeholder: None,
                    value: None,
                    choices: (1..=3)
                        .map(|i| Choice {
                            id: format!("c{i}"),
                            title: format!("Choice {i}"),
                        })
                        .collect(),
                    word: None,
                }],
            });
        }
        sink.done(self.toast.then(|| "Done".into()));
    }
}

fn sink_id(s: &Sink) -> u64 {
    s.id()
}

fn meta(id: &str, prefix: &str, title: &str, main: bool) -> ModeMeta {
    ModeMeta {
        id: id.into(),
        prefix: prefix.into(),
        title: title.into(),
        main,
        ..ModeMeta::default()
    }
}

fn it(id: &str, title: &str) -> Item {
    Item::new(id, title)
}

struct T {
    e: Engine,
    log: Log,
}

impl T {
    fn new(modes: Vec<(ModeMeta, Vec<Item>)>) -> T {
        let log: Log = Arc::default();
        let boxed: Vec<Box<dyn Mode>> = modes
            .into_iter()
            .map(|(meta, items)| {
                Box::new(Fake {
                    meta,
                    items,
                    log: log.clone(),
                    toast: true,
                }) as Box<dyn Mode>
            })
            .collect();
        let mut e = Engine::new(boxed, None);
        e.a.day = Some(1000);
        e.show();
        T { e, log }
    }
    fn std() -> T {
        T::new(vec![
            (meta("search", "", "Search the web", true), vec![]),
            (
                meta("apps", "", "Applications", true),
                vec![it("firefox.desktop", "Firefox"), it("foot.desktop", "Foot")],
            ),
            (meta("wifi", "w", "Wi-Fi", false), vec![it("n1", "Home")]),
            (
                meta("symbols", "s", "Symbols", false),
                vec![it("a", "Arrow"), it("b", "Bullet"), it("c", "Check")],
            ),
            (
                ModeMeta {
                    submit: true,
                    ..meta("translate", "t", "Translate", false)
                },
                vec![],
            ),
            (meta("runner", "", "Run a command", false), vec![]),
        ])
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
        self.e.all_rows().into_iter().map(|r| r.title).collect()
    }
    fn rows(&self) -> Vec<Row> {
        self.e.all_rows()
    }
    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
    fn configure(&mut self, f: impl FnOnce(&mut Settings)) -> Vec<String> {
        let mut s = Settings::default();
        f(&mut s);
        self.e
            .configure(&s, true)
            .into_iter()
            .map(|p| p.text)
            .collect()
    }
    fn chip(&self) -> String {
        self.e.model().input.prefix
    }
}

fn actions() -> Vec<GlobalAction> {
    vec![GlobalAction {
        mode: "symbols".into(),
        id: "new".into(),
        title: "New symbol set".into(),
        subtitle: None,
    }]
}

// ----- U3 usage ---------------------------------------------------------------------------

#[test]
fn ephemeral_items_never_recorded() {
    let mut t = T::new(vec![(
        meta("m", "m", "M", false),
        vec![
            Item {
                ephemeral: true,
                ..it("e", "Eph")
            },
            it("k", "Kept"),
        ],
    )]);
    t.typ(">m ").key("enter");
    assert!(t.e.usage().items.is_empty());
    t.e.show();
    t.typ(">m ").key("down").key("enter");
    assert_eq!(t.e.usage().items.len(), 1);
    assert!(t.e.usage().items.contains_key("m\u{1f}k"));
}

#[test]
fn flush_only_when_dirty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("usage.json");
    let mut t = T::std();
    t.e.set_usage_file(Some(path.clone()));
    t.e.hide();
    assert_eq!(t.e.a.writes, 0);
    assert!(!path.exists());
    t.e.show();
    t.typ(">s ").key("enter");
    t.e.hide();
    t.e.hide();
    assert_eq!(t.e.a.writes, 1, "hide twice = one write");
    let u = frecency::Usage::load(&path);
    assert!(u.items.contains_key("symbols\u{1f}a"));
    t.e.set_usage_file(Some(path));
    assert_eq!(t.e.usage().items.len(), 1, "loaded back");
}

// ----- U4 root search ---------------------------------------------------------------------

#[test]
fn root_lists_modes_and_actions() {
    let mut t = T::std();
    t.e.set_actions(actions());
    t.typ("sym");
    let rows = t.rows();
    assert_eq!(rows[0].title, "Symbols");
    assert_eq!(rows[0].section.as_deref(), Some("Commands"));
    assert_eq!(rows[0].subtitle.as_deref(), Some(">s"));
    assert_eq!(rows[1].title, "New symbol set");
    // the Actions section does not list it a second time
    assert_eq!(
        t.titles().iter().filter(|x| *x == "New symbol set").count(),
        1
    );
    // empty query: the Actions section is back
    t.e.show();
    assert!(t.titles().contains(&"New symbol set".to_string()));
    // choosing the action row runs it
    t.typ("new sym").key("enter");
    assert_eq!(t.log(), ["action symbols new None {}"]);
    assert!(
        t.e.usage()
            .items
            .contains_key("root\u{1f}action:symbols\0new")
    );
}

#[test]
fn root_mode_row_types_prefix() {
    let mut t = T::std();
    t.typ("wi").key("enter");
    assert_eq!(t.chip(), "w", "entered wifi through >w");
    assert_eq!(t.titles(), ["Home"]);
    assert!(t.e.usage().items.contains_key("root\u{1f}mode:wifi"));
    // a prefix-less mode is entered directly
    t.e.show();
    t.typ("run a").key("enter");
    assert_eq!(
        t.e.model().status.as_deref(),
        Some("Run a command"),
        "in the runner mode"
    );
}

// ----- U3 bonus ---------------------------------------------------------------------------

#[test]
fn plugin_score_order_kept_without_frecency_flag() {
    let scored = |id: &str, t: &str| Item {
        score: Some(0.0),
        ..it(id, t)
    };
    let mut t = T::new(vec![(
        meta("p.m", "q", "P", false),
        vec![scored("a", "A"), scored("b", "B")],
    )]);
    for _ in 0..3 {
        t.e.bump("p.m", "b");
    }
    t.typ(">q ");
    assert_eq!(t.titles(), ["A", "B"]);
    t.e.set_frecency_modes(vec!["p.m".into()]);
    t.e.show();
    t.typ(">q ");
    assert_eq!(t.titles(), ["B", "A"]);
}

#[test]
fn empty_query_orders_pins_frecency_mode() {
    let mut t = T::std();
    t.e.bump("symbols", "c");
    t.e.bump("symbols", "b");
    t.e.bump("symbols", "b");
    t.e.a.usage.toggle_pin(Pin {
        mode: "symbols".into(),
        item: "c".into(),
        title: "Check".into(),
        url: None,
    });
    t.e.sync_pins();
    t.typ(">s ");
    assert_eq!(t.titles(), ["Check", "Bullet", "Arrow"]);
    // and a query keeps the tiers: "ar" only matches Arrow
    t.typ("ar");
    assert_eq!(t.titles(), ["Arrow"]);
}

// ----- U5 aliases -------------------------------------------------------------------------

#[test]
fn alias_item_is_first_root_row() {
    let mut t = T::std();
    let p = t.configure(|s| {
        s.alias.insert("ff".into(), "apps:firefox.desktop".into());
    });
    assert!(p.is_empty(), "{p:?}");
    t.typ("ff");
    let rows = t.rows();
    assert_eq!(rows[0].title, "Firefox");
    assert_eq!(rows[0].section.as_deref(), Some("Commands"));
    t.key("enter");
    assert_eq!(
        t.log(),
        ["action apps default Some(\"firefox.desktop\") {}"]
    );
    assert!(t.e.usage().items.contains_key("apps\u{1f}firefox.desktop"));
}

#[test]
fn alias_mode_acts_as_prefix() {
    let mut t = T::std();
    t.configure(|s| {
        s.alias.insert("sy".into(), "symbols".into());
        s.alias.insert("ap".into(), "apps".into());
    });
    t.typ(">sy");
    assert_eq!(t.chip(), "s");
    assert_eq!(t.e.text(), "");
    t.e.show();
    t.typ(">sy bul");
    assert_eq!(t.chip(), "s");
    assert_eq!(t.titles(), ["Bullet"]);
    // a prefix-less mode takes the alias as its prefix
    t.e.show();
    t.typ(">ap ");
    assert_eq!(t.chip(), "ap");
    assert_eq!(t.titles(), ["Firefox", "Foot"]);
}

#[test]
fn alias_url_fills_query() {
    let mut t = T::std();
    t.configure(|s| {
        s.alias
            .insert("gh".into(), "https://github.com/search?q={query}".into());
    });
    t.typ("gh rust book");
    assert_eq!(t.titles()[0], "gh “rust book”");
    t.key("enter");
    let out = t.e.take_out();
    assert!(
        out.contains(&Out::Effect {
            mode: "search".into(),
            rid: None,
            effect: Effect::OpenUrl {
                url: "https://github.com/search?q=rust+book".into()
            }
        }),
        "{out:?}"
    );
    assert!(out.contains(&Out::Hide));
    assert!(t.e.usage().items.is_empty(), "url rows are not recorded");
}

#[test]
fn prefix_override_and_removal() {
    let mut t = T::std();
    let p = t.configure(|s| {
        s.prefix.insert("wifi".into(), "wf".into());
        s.prefix.insert("symbols".into(), "".into());
        s.prefix.insert("translate".into(), "w".into());
    });
    assert!(p.is_empty(), "{p:?}");
    t.typ(">wf ");
    assert_eq!(t.chip(), "wf");
    assert_eq!(t.titles(), ["Home"]);
    t.e.show();
    t.typ(">w ");
    assert_eq!(t.chip(), "w");
    assert_eq!(t.e.model().status.as_deref(), Some("Translate"));
    t.e.show();
    t.typ(">s ");
    assert_eq!(t.chip(), "", "symbols lost its prefix");
    // clash: the user's prefix wins, the loser is named
    let p = t.configure(|s| {
        s.prefix.insert("wifi".into(), "s".into());
    });
    assert_eq!(
        p,
        [
            "palette.toml: prefix \"s\" for \"wifi\" is also used by \"symbols\"; \"symbols\" loses it"
        ]
    );
    t.e.show();
    t.typ(">s ");
    assert_eq!(t.titles(), ["Home"]);
    // dropping the override gives the own prefixes back
    t.configure(|_| {});
    t.e.show();
    t.typ(">s ");
    assert_eq!(t.titles(), ["Arrow", "Bullet", "Check"]);
}

#[test]
fn two_letter_alias_does_not_delay_short_prefix() {
    let mut t = T::std();
    t.configure(|s| {
        s.alias.insert("ss".into(), "apps:foot.desktop".into());
        s.alias
            .insert("wq".into(), "https://example.org/?q={query}".into());
    });
    t.typ(">s");
    assert_eq!(t.chip(), "s", "entered at once, no wait for a space");
    t.e.show();
    t.typ(">w");
    assert_eq!(t.chip(), "w");
}

// ----- U6 fallbacks -----------------------------------------------------------------------

const QUERIES: [&str; 5] = ["rust", "fire", "s", "translate me", "zzz"];

#[test]
fn fallback_default_equals_today() {
    let mut golden = Vec::new();
    for q in QUERIES {
        let mut t = T::std();
        t.typ(q);
        golden.push(t.rows());
    }
    for (q, want) in QUERIES.iter().zip(golden) {
        let mut t = T::std();
        t.configure(|_| {});
        t.typ(q);
        assert_eq!(t.rows(), want, "{q}");
        assert!(t.titles().iter().any(|x| x.starts_with("Translate “")));
    }
}

#[test]
fn fallback_user_order() {
    let mut t = T::std();
    let p = t.configure(|s| {
        s.fallback.order = Some(vec![
            "translate".into(),
            "search:ddg".into(),
            "run".into(),
            "foo".into(),
        ]);
    });
    assert_eq!(
        p,
        ["palette.toml: fallback: unknown entry \"foo\" (skipped)"]
    );
    t.typ("zzz");
    let titles = t.titles();
    let tail: Vec<&str> = titles
        .iter()
        .rev()
        .take(3)
        .rev()
        .map(String::as_str)
        .collect();
    assert_eq!(
        tail,
        ["Translate “zzz”", "Search ddg", "Run a command “zzz”"]
    );
    assert!(!titles.iter().any(|x| x == "Search google"));
    // the runner offer enters the prefix-less mode with the text
    t.key("up").key("enter");
    assert_eq!(t.e.model().status.as_deref(), Some("Run a command"));
    assert_eq!(t.e.text(), "zzz");
}

// ----- U10 confirm ------------------------------------------------------------------------

fn confirm_modes() -> T {
    let mut t = T::new(vec![(
        meta("system", "z", "System", false),
        vec![
            Item {
                confirm: Some("Power off now?".into()),
                ..it("off", "Power off")
            },
            Item {
                actions: vec![ItemAction {
                    id: "rm".into(),
                    title: "Delete".into(),
                    key: Some("ctrl+d".into()),
                    confirm: Some("Delete entry?".into()),
                    destructive: true,
                }],
                ..it("lock", "Lock")
            },
        ],
    )]);
    t.typ(">z ");
    t
}

#[test]
fn confirm_yes_sends_action() {
    let mut t = confirm_modes();
    t.key("enter");
    assert!(t.log().is_empty());
    match t.e.model().view {
        View::Prompt(p) => {
            assert_eq!(p.label, "Power off now?");
            assert_eq!(p.kind, StepKind::Confirm);
        }
        v => panic!("{v:?}"),
    }
    t.key("enter");
    assert!(t.log().is_empty(), "Enter alone does not confirm");
    t.typ("y").key("enter");
    assert_eq!(t.log(), ["action system default Some(\"off\") {}"]);
    assert!(t.e.usage().items.contains_key("system\u{1f}off"));
    // an action's confirm
    let mut t = confirm_modes();
    t.key("down").key("ctrl+d");
    assert!(t.log().is_empty());
    t.typ("y").key("enter");
    assert_eq!(t.log(), ["action system rm Some(\"lock\") {}"]);
}

#[test]
fn confirm_no_sends_nothing() {
    let mut t = confirm_modes();
    t.key("enter").key("esc");
    assert!(matches!(t.e.model().view, View::List));
    assert_eq!(t.titles(), ["Power off", "Lock"]);
    t.key("down").key("ctrl+d").typ("n").key("enter").key("esc");
    assert!(t.log().is_empty());
}

#[test]
fn no_cap_no_host_prompt() {
    // no `confirm` on the item or action (even a destructive one): no host step
    let mut t = T::new(vec![(
        meta("m", "m", "M", false),
        vec![Item {
            actions: vec![ItemAction {
                id: "rm".into(),
                title: "Delete".into(),
                key: Some("ctrl+d".into()),
                destructive: true,
                ..ItemAction::default()
            }],
            ..it("a", "A")
        }],
    )]);
    t.typ(">m ").key("ctrl+d");
    assert_eq!(t.log(), ["action m rm Some(\"a\") {}"]);
    t.key("enter");
    assert_eq!(t.log().len(), 2);
}

// ----- U11 pins and digits ----------------------------------------------------------------

#[test]
fn pins_lead_empty_root() {
    let mut t = T::std();
    t.typ(">s ").key("down").key("alt+p");
    assert_eq!(t.e.model().toast.map(|x| x.text).as_deref(), Some("Pinned"));
    t.e.show();
    let rows = t.rows();
    assert_eq!(rows[0].title, "Bullet");
    assert_eq!(rows[0].section.as_deref(), Some("Pinned"));
    t.key("enter");
    assert_eq!(t.log(), ["action symbols default Some(\"b\") {}"]);
    // unpin
    t.e.show();
    t.typ(">s ");
    assert_eq!(
        t.titles()[0],
        "Bullet",
        "pinned and used: first in the mode"
    );
    t.key("alt+p");
    t.e.show();
    assert_ne!(t.rows().first().map(|r| r.title.as_str()), Some("Bullet"));
    assert!(t.e.usage().pins.is_empty());
}

#[test]
fn alt_digit_picks_visible_row() {
    let mut t = T::std();
    t.typ(">s ").key("alt+3");
    assert_eq!(t.log(), ["action symbols default Some(\"c\") {}"]);
    t.e.show();
    t.typ(">s ").key("alt+9");
    assert_eq!(t.log().len(), 1, "no row 9: nothing");
}

#[test]
fn prompt_choice_digit_1_to_9() {
    let mut t = T::std();
    t.e.set_actions(vec![GlobalAction {
        mode: "symbols".into(),
        id: "pick".into(),
        title: "Pick one".into(),
        subtitle: None,
    }]);
    // Actions section row (empty query)
    let n = t.titles().iter().position(|x| x == "Pick one").unwrap();
    for _ in 0..n {
        t.key("down");
    }
    t.key("enter");
    assert!(matches!(t.e.model().view, View::Prompt(_)));
    t.typ("2");
    assert_eq!(
        t.log()[1],
        "action symbols pick None {\"which\": \"c2\"}",
        "{:?}",
        t.log()
    );
}

// ----- review: stored rows keep `confirm`, ephemeral / synthetic never in Recent ----------

#[test]
fn pinned_and_recent_rows_still_confirm() {
    let mut t = confirm_modes();
    // pinned before it was ever chosen
    t.key("alt+p");
    t.e.show();
    assert_eq!(t.titles()[0], "Power off");
    t.key("enter");
    assert!(matches!(t.e.model().view, View::Prompt(_)), "pin asks");
    t.key("esc");
    assert!(t.log().is_empty());
    // a Recent replay asks too
    let mut t = T::new(vec![(
        meta("m", "m", "M", false),
        vec![Item {
            confirm: Some("Sure?".into()),
            recent: true,
            ..it("x", "Wipe")
        }],
    )]);
    t.typ(">m ").key("enter").typ("y").key("enter");
    assert_eq!(t.log().len(), 1);
    t.e.show();
    assert_eq!(t.rows()[0].section.as_deref(), Some("Recent"));
    t.key("enter");
    assert!(matches!(t.e.model().view, View::Prompt(_)), "recent asks");
    t.typ("y").key("enter");
    assert_eq!(t.log().len(), 2);
}

#[test]
fn ephemeral_and_synthetic_rows_not_in_recent() {
    let mut t = T::new(vec![
        (meta("search", "", "Search the web", true), vec![]),
        (
            meta("m", "m", "M", false),
            vec![Item {
                ephemeral: true,
                url: Some("https://e.example".into()),
                ..it("e", "Eph")
            }],
        ),
    ]);
    t.configure(|s| {
        s.alias
            .insert("gh".into(), "https://x.example/?q={query}".into());
    });
    t.typ(">m ").key("enter");
    t.e.show();
    t.typ("gh a").key("enter");
    assert!(
        t.e.recents().global.is_empty(),
        "{:?}",
        t.e.recents().global
    );
    assert!(t.e.usage().items.is_empty());
}

#[test]
fn alias_to_unseen_item_opens_the_mode() {
    let mut t = confirm_modes();
    t.configure(|s| {
        s.alias.insert("po".into(), "system:off".into());
    });
    t.e.show();
    t.typ("po").key("enter");
    assert_eq!(t.chip(), "z", "opened the mode, ran nothing");
    assert!(t.log().is_empty());
    // once chosen (and confirmed) the alias runs it, still asking
    t.typ("").key("enter").typ("y").key("enter");
    assert_eq!(t.log().len(), 1);
    t.e.show();
    t.typ("po").key("enter");
    assert!(matches!(t.e.model().view, View::Prompt(_)));
}

#[test]
fn url_alias_with_non_ascii_text_does_not_panic() {
    let mut t = T::std();
    t.configure(|s| {
        s.alias
            .insert("gh".into(), "https://x.example/?q={query}".into());
    });
    t.typ("ẞh x");
    t.e.show();
    t.typ("GH ẞ");
    assert_eq!(t.titles()[0], "gh “ẞ”");
}

#[test]
fn replaced_mode_gets_its_new_own_prefix() {
    let mut t = T::std();
    t.configure(|s| {
        s.prefix.insert("wifi".into(), "wf".into());
    });
    t.e.add_mode(Box::new(Fake {
        meta: meta("symbols", "y", "Symbols", false),
        items: vec![it("z", "Zed")],
        log: t.log.clone(),
        toast: true,
    }));
    t.configure(|s| {
        s.prefix.insert("wifi".into(), "wf".into());
    });
    t.e.show();
    t.typ(">y ");
    assert_eq!(t.titles(), ["Zed"]);
}

// ----- parity: app launches rank the root apps list ----------------------------------------

#[test]
fn launched_app_leads_root_apps_empty_and_filtered() {
    let mut t = T::new(vec![(
        meta("apps", "", "Applications", true),
        vec![
            it("a.desktop", "Alpha Editor"),
            it("b.desktop", "Beta Editor"),
            it("c.desktop", "Gamma Editor"),
        ],
    )]);
    t.typ("gamma").key("Enter");
    t.e.show();
    let apps = |t: &T| {
        t.titles()
            .into_iter()
            .filter(|x| x.ends_with("Editor"))
            .collect::<Vec<_>>()
    };
    assert_eq!(apps(&t), ["Gamma Editor", "Alpha Editor", "Beta Editor"]);
    t.typ("editor");
    assert_eq!(apps(&t), ["Gamma Editor", "Alpha Editor", "Beta Editor"]);
}
