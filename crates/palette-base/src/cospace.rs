//! Built-in mode: cospace (`cs`, also in the main search for [`MAIN_WORDS`]): lay out the
//! windows of the workspace, and move the focused window, or any other one, to a workspace. The
//! focus of the desktop stays on that window while the palette has the keyboard, so an action
//! runs as its key binding would. Also here: what `windows` and `workspaces` show on cospace.

use magic_sys::cospace::{self, Layout, State, Window};
use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Badge, Choice, Item, ItemAction, PromptStep, StepKind, Tone};

/// (action of cospace, title, subtitle, more words that find it)
const LAYOUTS: &[(&str, &str, &str, &str)] = &[
    (
        "arrange columns",
        "Layout: columns",
        "All windows side by side",
        "arrange side vertical",
    ),
    (
        "arrange rows",
        "Layout: rows",
        "All windows below each other",
        "arrange stack horizontal",
    ),
    (
        "arrange main",
        "Layout: main window",
        "This window large on the left, the others beside it",
        "arrange master large",
    ),
    (
        "arrange grid",
        "Layout: grid",
        "All windows in a grid",
        "arrange tiles",
    ),
    (
        "arrange auto",
        "Layout: automatic",
        "Whatever suits the screen and the number of windows",
        "arrange auto",
    ),
    (
        "balance",
        "Layout: equal sizes",
        "Keep the layout, make the windows equally large",
        "balance",
    ),
    (
        "toggle-split",
        "Layout: turn the split",
        "Side by side or below each other, for this window and its neighbor",
        "toggle rotate",
    ),
    (
        "maximize",
        "Maximize window",
        "Only this window, below the bar; again to go back",
        "layout",
    ),
    (
        "fullscreen",
        "Fullscreen window",
        "This window without the bar; again to go back",
        "layout",
    ),
    (
        "float",
        "Float window",
        "Let this window float, or tile it again",
        "layout tile",
    ),
    (
        "link",
        "Link windows",
        "Make this window and its neighbors a group; again to take in more",
        "layout group",
    ),
    (
        "unlink",
        "Unlink windows",
        "Take the group of this window apart",
        "layout group",
    ),
    (
        "undo",
        "Undo layout change",
        "Take back the last change of the layout, or the last close",
        "layout back",
    ),
    (
        "redo",
        "Redo layout change",
        "Make the change again that undo took back",
        "layout",
    ),
];

/// What a line in the main search starts with to be about cospace, as whole words: its rows come
/// before the apps there, so `link` still finds LinkedIn.
const MAIN_WORDS: &[&str] = &[
    "layout",
    "arrange",
    "columns",
    "rows",
    "grid",
    "balance",
    "maximize",
    "fullscreen",
    "float",
    "unlink",
    "undo",
    "redo",
    "move",
    "send",
    "preset",
];

/// Workspaces of a profile that a key reaches.
const NUMBERED: u32 = 10;

const NOTE: &str = "note";

/// Every word of `query` starts a word of `text`.
fn matches(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    let words: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|q| words.iter().any(|w| w.starts_with(q)))
}

/// Whether the main search has a reason to ask cospace.
fn concerns(query: &str) -> bool {
    let first = query.split_whitespace().next().unwrap_or_default();
    MAIN_WORDS.contains(&first.to_lowercase().as_str())
}

/// `workspace 3`, or `workspace 3 (home)` in a profile that is not in use.
pub fn called(s: &State, name: &str) -> String {
    match name.split_once('/') {
        Some((p, n)) if s.profile() == Some(p) => format!("workspace {n}"),
        Some((p, n)) => format!("workspace {n} ({p})"),
        None if name == "stage" => "the stage".into(),
        None => format!("workspace {name}"),
    }
}

fn upper(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// Workspaces to move a window to that is on `from`: the numbered ones of the profile in use, what
/// else there is, then the numbered ones of the other profiles.
pub fn targets(s: &State, from: Option<&str>) -> Vec<String> {
    let numbered = |p: Option<&str>| {
        let name = |n: u32| p.map_or(n.to_string(), |p| format!("{p}/{n}"));
        (1..=NUMBERED).map(name).collect::<Vec<_>>()
    };
    let mut out = numbered(s.profile());
    let there = s.workspaces.iter().map(|w| w.name.clone());
    let others = s.profiles.iter().filter(|p| !p.1);
    let others = others.flat_map(|p| numbered(Some(&p.0)));
    let (of_profile, rest): (Vec<_>, Vec<_>) = there.partition(|n| {
        n.split_once('/')
            .is_some_and(|(p, _)| s.profile() != Some(p))
    });
    for name in rest.into_iter().chain(others).chain(of_profile) {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out.retain(|n| Some(n.as_str()) != from);
    out
}

/// `on DP-1 · 2 windows: ~ zsh · Inbox`
fn on_it(s: &State, name: &str) -> String {
    let names: Vec<&str> = s
        .windows
        .iter()
        .filter(|w| w.workspace == name)
        .map(Window::name)
        .collect();
    let windows = match names.len() {
        0 => "empty".to_string(),
        1 => format!("1 window: {}", names[0]),
        n => format!("{n} windows: {}", names.join(" · ")),
    };
    let there = s.workspaces.iter().find(|w| w.name == name);
    match there.and_then(|w| w.output.as_ref()) {
        Some(o) if s.monitors.len() > 1 => format!("on {o} · {windows}"),
        _ => windows,
    }
}

/// Monitors beside the one with the focus: `(direction, name)`, the nearest one of each side.
fn beside(s: &State) -> Vec<(&'static str, String)> {
    let here = s.workspaces.iter().find(|w| w.focused);
    let here = here.and_then(|w| w.output.as_ref());
    let Some(at) = s.monitors.iter().find(|m| Some(&m.0) == here) else {
        return Vec::new();
    };
    let sides = [
        ("left", -1, 0),
        ("right", 1, 0),
        ("up", 0, -1),
        ("down", 0, 1),
    ];
    let gap = |m: &(String, i64, i64, i64, i64), dx: i64, dy: i64| match (dx, dy) {
        (-1, _) => at.1 - (m.1 + m.3),
        (1, _) => m.1 - (at.1 + at.3),
        (_, -1) => at.2 - (m.2 + m.4),
        _ => m.2 - (at.2 + at.4),
    };
    sides
        .into_iter()
        .filter_map(|(side, dx, dy)| {
            let there = s.monitors.iter().filter(|m| gap(m, dx, dy) >= 0);
            let near = there.min_by_key(|m| gap(m, dx, dy))?;
            Some((side, near.0.clone()))
        })
        .collect()
}

fn row(id: String, title: String, subtitle: String) -> Item {
    Item {
        subtitle: Some(subtitle),
        // The order here stays; these are no programs to remember.
        score: Some(0.0),
        ephemeral: true,
        ..Item::new(id, title)
    }
}

/// Puts the windows here into a layout of the user, or opens it elsewhere if none of them belongs to it.
fn layout_row(s: &State, l: &Layout) -> Item {
    let here = s.workspaces.iter().find(|w| w.focused);
    let empty = !here.is_some_and(|h| s.windows.iter().any(|w| w.workspace == h.name));
    let elsewhere = !empty && l.missing.len() == l.places;
    let windows = match l.places {
        1 => "1 window".to_string(),
        n => format!("{n} windows"),
    };
    let sub = if empty {
        format!("Opens {windows}")
    } else if elsewhere {
        format!("Opens {windows} on a new workspace")
    } else if l.missing.is_empty() {
        "Fits the windows here".into()
    } else {
        format!(
            "Puts the windows here in place, without {}",
            l.missing.join(", ")
        )
    };
    let verb = if elsewhere { "layout-new" } else { "layout" };
    let action = |id: &str, title: &str, key: &str| ItemAction {
        id: id.into(),
        title: title.into(),
        key: Some(key.into()),
        ..Default::default()
    };
    let mut actions = Vec::new();
    if !elsewhere {
        actions.push(action("new", "Open on a new workspace", "alt+enter"));
    }
    if !empty && !elsewhere && !l.missing.is_empty() {
        actions.push(action("fill", "Also start what is missing", "alt+s"));
    }
    Item {
        actions,
        ..row(
            format!("run:{verb} {}", l.name),
            format!("Layout: {}", l.name),
            sub,
        )
    }
}

/// The rows of the mode for `query`.
pub fn rows(s: &State, query: &str) -> Vec<Item> {
    let mut out: Vec<(Item, String)> = Vec::new();
    // What fits first.
    let mut layouts: Vec<&Layout> = s.layouts.iter().collect();
    layouts.sort_by_key(|l| (!l.fits, l.missing.len() == l.places));
    for l in layouts {
        out.push((layout_row(s, l), "arrange open".into()));
    }
    for (action, title, sub, words) in LAYOUTS {
        let item = row(format!("run:{action}"), (*title).into(), (*sub).into());
        out.push((item, (*words).into()));
    }
    let focused = s.focused();
    if let Some(w) = focused {
        for name in targets(s, Some(&w.workspace)) {
            let item = Item {
                actions: vec![ItemAction {
                    id: "go".into(),
                    title: "Move and go there".into(),
                    key: Some("alt+enter".into()),
                    ..Default::default()
                }],
                ..row(
                    format!("send:{name}"),
                    format!("Move window to {}", called(s, &name)),
                    on_it(s, &name),
                )
            };
            out.push((item, "send".into()));
        }
    }
    if s.windows.len() > usize::from(focused.is_some()) {
        out.push((
            row(
                "other".into(),
                "Move another window…".into(),
                "Choose the window, then the workspace".into(),
            ),
            "send workspace".into(),
        ));
    }
    for (side, monitor) in beside(s) {
        let place = match side {
            "left" => "on the left",
            "right" => "on the right",
            "up" => "above",
            _ => "below",
        };
        out.push((
            row(
                format!("run:workspace-output {side}"),
                format!("Move this workspace to the monitor {place}"),
                monitor,
            ),
            "send".into(),
        ));
    }
    for name in &s.presets {
        out.push((
            row(
                format!("run:preset {name}"),
                format!("Open preset {name}"),
                "Its workspaces with their windows".into(),
            ),
            "layout".into(),
        ));
    }
    out.into_iter()
        .filter(|(i, words)| matches(&format!("{} {words}", i.title), query))
        .map(|(i, _)| i)
        .collect()
}

/// The rows of the mode `windows`.
pub fn window_rows(s: &State) -> Vec<Item> {
    let row = |w: &Window| Item {
        subtitle: Some(format!("{} · {}", w.app_id, called(s, &w.workspace))),
        icon: Some(w.app_id.to_lowercase()),
        badge: (s.focused == Some(w.id)).then(|| Badge {
            text: "focused".into(),
            tone: Tone::Ok,
        }),
        actions: vec![
            ItemAction {
                id: "move".into(),
                title: "Move to workspace…".into(),
                key: Some("alt+m".into()),
                ..Default::default()
            },
            ItemAction {
                id: "close".into(),
                title: "Close window".into(),
                confirm: Some(format!("Close “{}”?", w.name())),
                destructive: true,
                ..Default::default()
            },
        ],
        ..Item::new(w.id.to_string(), w.name())
    };
    s.windows.iter().map(row).collect()
}

/// The rows of the mode `workspaces`: most windows first, as on the other desktops.
pub fn workspace_rows(s: &State) -> Vec<Item> {
    let count = |name: &str| s.windows.iter().filter(|w| w.workspace == name).count();
    let mut all: Vec<_> = s.workspaces.iter().collect();
    all.sort_by_key(|w| std::cmp::Reverse(count(&w.name)));
    let here = s.focused().map(|w| w.workspace.as_str());
    all.into_iter()
        .map(|w| Item {
            subtitle: Some(on_it(s, &w.name)),
            badge: w.focused.then(|| Badge {
                text: "current".into(),
                tone: Tone::Ok,
            }),
            actions: match here {
                Some(here) if here != w.name => vec![ItemAction {
                    id: "send".into(),
                    title: "Move the focused window here".into(),
                    key: Some("alt+m".into()),
                    ..Default::default()
                }],
                _ => Vec::new(),
            },
            ..Item::new(&w.name, upper(&called(s, &w.name)))
        })
        .collect()
}

fn choice(name: &str, label: &str, choices: Vec<Choice>) -> PromptStep {
    PromptStep {
        name: name.into(),
        label: label.into(),
        kind: StepKind::Choice,
        placeholder: None,
        value: None,
        choices,
        word: None,
    }
}

fn to_step(s: &State, from: Option<&str>) -> PromptStep {
    let all = targets(s, from).into_iter().map(|id| Choice {
        title: format!("{}: {}", upper(&called(s, &id)), on_it(s, &id)),
        id,
    });
    choice("to", "Workspace", all.collect())
}

/// Asks for the workspace, for the window too without `id`; answered by [`act`] as `move_to`.
fn ask(s: &State, id: Option<&str>, sink: &Sink) {
    let Some(id) = id else {
        let windows = s.windows.iter().map(|w| Choice {
            id: w.id.to_string(),
            title: format!("{} ({})", w.name(), called(s, &w.workspace)),
        });
        let window = choice("window", "Window", windows.collect());
        return sink.prompt(
            "Move a window",
            "move_to",
            None,
            vec![window, to_step(s, None)],
        );
    };
    let Some(w) = s.windows.iter().find(|w| w.id.to_string() == id) else {
        return sink.error("that window is gone");
    };
    let title = format!("Move “{}”", w.name());
    let steps = vec![to_step(s, Some(&w.workspace))];
    sink.prompt(title, "move_to", Some(id.into()), steps);
}

fn v(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// The arguments of `cospace ctl`, one call after the other. `None`: not something to run.
fn calls(mode: &str, a: &ActionReq) -> Option<Vec<Vec<String>>> {
    let item = a.item.as_deref();
    if a.action == "move_to" {
        let window = item.or(a.inputs.get("window").map(String::as_str))?;
        return Some(vec![v(&["send-window", window, a.inputs.get("to")?])]);
    }
    let item = item?;
    Some(match (mode, a.action.as_str()) {
        ("windows", "close") => vec![v(&["close-window", item])],
        ("windows", _) => vec![v(&["focus-window", item])],
        ("workspaces", "send") => vec![v(&["send", item])],
        ("workspaces", _) => vec![v(&["workspace", item])],
        (_, action) => {
            if let (Some(name), "new" | "fill") = (item.strip_prefix("run:layout "), action) {
                vec![v(&[&format!("layout-{action}"), name])]
            } else if let Some(words) = item.strip_prefix("run:") {
                let words: Vec<&str> = words.split(' ').collect();
                vec![v(&words)]
            } else {
                let to = item.strip_prefix("send:")?;
                let mut out = vec![v(&["send", to])];
                if action == "go" {
                    out.push(v(&["workspace", to]));
                }
                out
            }
        }
    })
}

fn run(calls: &[Vec<String>]) -> Result<(), String> {
    for call in calls {
        let call: Vec<&str> = call.iter().map(String::as_str).collect();
        cospace::ctl(&call).map_err(|e| format!("{e:#}"))?;
    }
    Ok(())
}

/// Answers a query with the rows that `rows` makes of the state.
pub fn list(
    sink: Sink,
    empty: &'static str,
    rows: impl FnOnce(&State) -> Vec<Item> + Send + 'static,
) {
    std::thread::spawn(move || match cospace::state() {
        Err(e) => sink.error(format!("{e:#}")),
        Ok(s) => {
            let r = rows(&s);
            if r.is_empty() {
                sink.empty(empty);
            } else {
                sink.items(r);
            }
        }
    });
}

/// An action of the mode `mode` (`cospace`, `windows` or `workspaces`). What goes wrong stays in
/// the palette, else it hides.
pub fn act(mode: &'static str, a: &ActionReq, sink: Sink) {
    let a = a.clone();
    std::thread::spawn(move || {
        let item = a.item.as_deref();
        let asks = match (mode, a.action.as_str()) {
            ("windows", "move") => true,
            ("cospace", "default") => item == Some("other"),
            _ => false,
        };
        if asks {
            return match cospace::state() {
                Ok(s) => ask(&s, item.filter(|i| *i != "other"), &sink),
                Err(e) => sink.error(format!("{e:#}")),
            };
        }
        match calls(mode, &a).map(|c| run(&c)) {
            Some(Err(e)) => sink.error(e),
            _ => sink.done(None),
        }
    });
}

struct Cospace {
    meta: ModeMeta,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Cospace { meta: ctx.meta })
}

impl Mode for Cospace {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        if !cospace::detect() {
            return sink.items(match q.main {
                true => Vec::new(),
                false => vec![Item::new(NOTE, "This needs the cospace desktop")],
            });
        }
        let text = q.text.clone();
        if !q.main {
            return list(sink, "No such action", move |s| rows(s, &text));
        }
        if !concerns(&text) {
            return sink.items(Vec::new());
        }
        std::thread::spawn(move || {
            // The main search is about other things too: no word of what went wrong.
            sink.items(cospace::state().map_or_else(|_| Vec::new(), |s| rows(&s, &text)));
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        if a.item.as_deref() == Some(NOTE) {
            return sink.done(None);
        }
        act("cospace", a, sink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use magic_sys::cospace::Workspace;

    fn window(id: u64, title: &str, workspace: &str) -> Window {
        Window {
            id,
            title: title.into(),
            app_id: "foot".into(),
            workspace: workspace.into(),
            rect: (0, 0, 10, 10),
        }
    }

    fn space(name: &str, output: Option<&str>, focused: bool) -> Workspace {
        Workspace {
            name: name.into(),
            output: output.map(Into::into),
            focused,
        }
    }

    fn state() -> State {
        State {
            windows: vec![window(7, "~ zsh", "1"), window(8, "Inbox", "3")],
            workspaces: vec![space("1", Some("eDP-1"), true), space("3", None, false)],
            focused: Some(7),
            monitors: vec![("eDP-1".into(), 0, 0, 100, 50)],
            ..State::default()
        }
    }

    fn profiles() -> State {
        State {
            windows: vec![window(7, "~ zsh", "work/1"), window(8, "Inbox", "home/12")],
            workspaces: vec![
                space("work/1", Some("eDP-1"), true),
                space("home/12", None, false),
            ],
            profiles: vec![("work".into(), true), ("home".into(), false)],
            ..state()
        }
    }

    fn ids(r: &[Item]) -> Vec<&str> {
        r.iter().map(|i| i.id.as_str()).collect()
    }

    fn req(action: &str, item: Option<&str>, inputs: &[(&str, &str)]) -> ActionReq {
        ActionReq {
            action: action.into(),
            item: item.map(Into::into),
            inputs: inputs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn layouts_and_places_are_found_by_their_words() {
        let s = state();
        assert_eq!(ids(&rows(&s, "columns")), ["run:arrange columns"]);
        assert_eq!(
            ids(&rows(&s, "layout gr")),
            ["run:arrange grid", "run:link", "run:unlink"]
        );
        assert_eq!(ids(&rows(&s, "arrange main")), ["run:arrange main"]);
        assert_eq!(ids(&rows(&s, "move 3")), ["send:3"]);
        assert_eq!(
            ids(&rows(&s, "send work 1")),
            ["send:10"],
            "1 is where it is"
        );
        assert_eq!(ids(&rows(&s, "another")), ["other"]);
        assert!(rows(&s, "firefox").is_empty());
        let all = rows(&s, "");
        assert_eq!(all.len(), LAYOUTS.len() + 9 + 1);
        let three = all.iter().find(|i| i.id == "send:3").unwrap();
        assert_eq!(three.title, "Move window to workspace 3");
        assert_eq!(three.subtitle.as_deref(), Some("1 window: Inbox"));
        assert_eq!(three.actions[0].key.as_deref(), Some("alt+enter"));
    }

    #[test]
    fn layouts_of_the_user_lead_with_what_fits() {
        let layout = |name: &str, missing: &[&str], fits| Layout {
            name: name.into(),
            places: 2,
            missing: missing.iter().map(ToString::to_string).collect(),
            fits,
        };
        let mut s = state();
        s.layouts = vec![
            layout("mail", &["a", "b"], false),
            layout("code", &["b"], false),
            layout("review", &[], true),
        ];
        let r = rows(&s, "");
        assert_eq!(
            ids(&r)[..3],
            [
                "run:layout review",
                "run:layout code",
                "run:layout-new mail"
            ]
        );
        assert_eq!(r[0].subtitle.as_deref(), Some("Fits the windows here"));
        let keys = |i: &Item| i.actions.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&r[0]), ["new"]);
        assert_eq!(keys(&r[1]), ["new", "fill"]);
        assert!(r[2].actions.is_empty());
        assert_eq!(ids(&rows(&s, "layout rev")), ["run:layout review"]);
        let one = |action| calls("cospace", &req(action, Some("run:layout code"), &[])).unwrap();
        assert_eq!(one("default"), [["layout", "code"]]);
        assert_eq!(one("new"), [["layout-new", "code"]]);
        assert_eq!(one("fill"), [["layout-fill", "code"]]);
        s.windows.clear();
        assert_eq!(rows(&s, "")[0].subtitle.as_deref(), Some("Opens 2 windows"));
    }

    #[test]
    fn the_main_search_is_about_cospace_only_by_its_words() {
        for word in MAIN_WORDS.iter().filter(|w| **w != "preset") {
            assert!(!rows(&state(), word).is_empty(), "{word}");
        }
        for (typed, wanted) in [
            ("columns", true),
            ("Move 3", true),
            ("send", true),
            ("", false),
            (" ", false),
            ("mov", false),
            ("link", false),
            ("firefox columns", false),
            ("3", false),
        ] {
            assert_eq!(concerns(typed), wanted, "{typed}");
        }
    }

    #[test]
    fn without_a_window_nothing_moves() {
        let s = State {
            focused: None,
            windows: Vec::new(),
            ..state()
        };
        assert_eq!(rows(&s, "").len(), LAYOUTS.len());
    }

    #[test]
    fn profiles_name_their_workspaces() {
        let s = profiles();
        let t = targets(&s, Some("work/1"));
        assert_eq!(t.len(), 9 + 10 + 1);
        assert_eq!((t[0].as_str(), t[9].as_str()), ("work/2", "home/1"));
        assert_eq!(t[19], "home/12");
        assert_eq!(called(&s, "work/2"), "workspace 2");
        assert_eq!(called(&s, "home/2"), "workspace 2 (home)");
        assert_eq!(ids(&rows(&s, "move 2")), ["send:work/2", "send:home/2"]);
        assert_eq!(ids(&rows(&s, "move home 2")), ["send:home/2"]);
    }

    #[test]
    fn monitors_beside_this_one() {
        let mut s = state();
        assert!(beside(&s).is_empty());
        s.monitors.push(("DP-1".into(), 100, -20, 200, 100));
        assert_eq!(beside(&s), [("right", "DP-1".to_string())]);
        let r = rows(&s, "monitor");
        assert_eq!(ids(&r), ["run:workspace-output right"]);
        assert_eq!(
            r[0].title,
            "Move this workspace to the monitor on the right"
        );
        s.workspaces[1].output = Some("DP-1".into());
        assert_eq!(on_it(&s, "3"), "on DP-1 · 1 window: Inbox");
    }

    #[test]
    fn windows_and_workspaces() {
        let w = window_rows(&state());
        assert_eq!(ids(&w), ["7", "8"]);
        assert_eq!(w[0].badge.as_ref().unwrap().text, "focused");
        assert_eq!(w[1].subtitle.as_deref(), Some("foot · workspace 3"));
        assert!(w[1].actions[1].confirm.is_some());
        let mut s = state();
        s.windows.push(window(9, "", "3"));
        let r = workspace_rows(&s);
        assert_eq!(ids(&r), ["3", "1"]);
        assert_eq!(r[0].title, "Workspace 3");
        assert_eq!(r[0].subtitle.as_deref(), Some("2 windows: Inbox · foot"));
        assert_eq!((r[0].actions.len(), r[1].actions.len()), (1, 0));
    }

    #[test]
    fn what_cospace_is_told() {
        let one = |mode, action, item| calls(mode, &req(action, Some(item), &[])).unwrap();
        assert_eq!(
            one("cospace", "default", "run:arrange main"),
            [["arrange", "main"]]
        );
        assert_eq!(one("cospace", "default", "send:3"), [["send", "3"]]);
        assert_eq!(
            one("cospace", "go", "send:work/3"),
            [["send", "work/3"], ["workspace", "work/3"]]
        );
        assert_eq!(one("windows", "default", "7"), [["focus-window", "7"]]);
        assert_eq!(one("windows", "close", "7"), [["close-window", "7"]]);
        assert_eq!(one("workspaces", "default", "3"), [["workspace", "3"]]);
        assert_eq!(one("workspaces", "send", "3"), [["send", "3"]]);
        let to = ("to", "3");
        assert_eq!(
            calls("windows", &req("move_to", Some("7"), &[to])).unwrap(),
            [["send-window", "7", "3"]]
        );
        assert_eq!(
            calls("cospace", &req("move_to", None, &[("window", "8"), to])).unwrap(),
            [["send-window", "8", "3"]]
        );
        assert_eq!(calls("cospace", &req("default", Some("x"), &[])), None);
    }

    #[test]
    fn asks_for_the_window_and_the_workspace() {
        use palette_core::proto::PluginMsg;
        let asked = |id| {
            let (sink, rx) = Sink::pair(1, "cospace");
            ask(&state(), id, &sink);
            rx.recv().unwrap().msg
        };
        let PluginMsg::Prompt { steps, item, .. } = asked(None) else {
            panic!()
        };
        assert_eq!((steps.len(), item), (2, None));
        assert_eq!(steps[0].choices[1].title, "Inbox (workspace 3)");
        let PluginMsg::Prompt { steps, item, .. } = asked(Some("8")) else {
            panic!()
        };
        assert_eq!(item.as_deref(), Some("8"));
        let to = &steps[0].choices;
        assert_eq!(to[0].title, "Workspace 1: 1 window: ~ zsh");
        assert!(to.iter().all(|c| c.id != "3"));
        assert!(matches!(asked(Some("99")), PluginMsg::Error { .. }));
    }
}
