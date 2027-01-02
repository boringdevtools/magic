//! Engine: state, mode stack, prompt flow. Port of REF `command-palette.ts` `createCommandPalette`
//! without the DOM: text and keys in, [`UiModel`] and [`Out`] (effects, hide, editor messages) out.
//!
//! Modes answer through a [`Sink`] into one channel the engine owns; [`Engine::pump`] applies what
//! arrived (built-ins usually answer inside the call, so the model is current right after a key).
//! Every request carries a fresh id; an answer whose id is not the one its slot waits for is stale
//! and dropped (REF `submitToken`/`searchToken`).
//!
//! Link tools: a tool prefix (`m`, `n`, `i` and contributed ones, from [`Links::tools`]) is routed
//! to the built-in `tools` mode with the query text `"<prefix> <text>"` (prefixes have no spaces).
//! A tool whose prefix a registered mode claims is left out (REF `applySettings`).
//!
//! Main search (nothing typed before `>`/`?`): recents, then every `main` mode except `convert` and
//! `search` (registry order), then the global actions, `convert`, `search`, and one offer row per
//! `submit` mode (REF `allRows`: capture/ask/recent/bookmarks/repo, actions, convert, web, offers).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use super::help;
use super::idmap;
use super::keys::{self, Command};
use super::prefix::{self, HELP_PREFIX, MODE_MARK, Parsed};
use super::rank::{Ranker, filter_words};
use super::recents::{Recent, Recents};
use super::window::{self, MAX_ITEMS, ROWS};
use crate::model::{DetailView, Input, PaletteKey, PromptView, Row, Toast, UiModel, View};
use crate::modes::{ActionReq, Answer, Links, Mode, ModeMeta, Query, Sink};
use crate::proto::{DetailFormat, Effect, Item, PluginMsg, PromptStep, StepKind, Tone};

/// Built-in mode ids the main search places after the actions.
const CONVERT: &str = "convert";
const SEARCH: &str = "search";
const TOOLS: &str = "tools";

/// A global action (`[[action]]` of a plugin manifest, or a built-in one): Enter sends
/// `action{action: id}` (no item) to `mode`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GlobalAction {
    pub mode: String,
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
}

/// What the engine asks the front end / daemon to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// Run an effect for `mode` (`palette_core::fx`); `rid` set = answer with `effect_result`.
    Effect {
        mode: String,
        rid: Option<String>,
        effect: Effect,
    },
    /// Hide the palette (after opening or copying something, Esc at the top, `hide` effect).
    Hide,
    /// A plugin `editor` message (T3.3), passed through.
    Editor { mode: String, msg: PluginMsg },
    /// `open_view` effect: open a plugin view (`<plugin>.<view>`).
    OpenView { view: String },
    /// Answer an effect the engine handled itself (`hide`, `set_query`, `open_view`, `refresh`)
    /// that carried a `rid`: send `effect_result{rid, ok:true}` to `mode`'s plugin.
    EffectResult { mode: String, rid: String },
}

/// Answers for one request.
#[derive(Debug, Clone, Default)]
struct Slot {
    id: u64,
    items: Vec<Item>,
    done: bool,
    empty_text: Option<String>,
    error: Option<String>,
    /// `items` are an earlier query's rows kept on screen until this request answers: the
    /// first answer replaces them even with `replace:false` (no stale rows on top).
    placeholder: bool,
}

impl Slot {
    fn waiting(id: u64) -> Slot {
        Slot {
            id,
            ..Slot::default()
        }
    }

    fn fixed(items: Vec<Item>) -> Slot {
        Slot {
            items,
            done: true,
            ..Slot::default()
        }
    }

    fn apply(&mut self, msg: PluginMsg) {
        match msg {
            PluginMsg::Items {
                items,
                more,
                replace,
                empty_text,
                ..
            } => {
                if replace || std::mem::take(&mut self.placeholder) {
                    self.items = items;
                } else {
                    self.items.extend(items);
                }
                self.items.truncate(MAX_ITEMS);
                self.done = !more;
                self.empty_text = empty_text;
                self.error = None;
            }
            PluginMsg::Error { message, .. } => {
                self.items.clear();
                self.done = true;
                self.error = Some(message);
            }
            _ => self.done = true,
        }
    }
}

/// A list behind a prefix (or an item's children, or an action's choices).
#[derive(Debug, Clone)]
struct ModeLevel {
    /// Index into `Engine::modes`.
    mode: usize,
    /// Tool prefix when `mode` is the tools mode.
    tool: Option<Tool>,
    /// Children trail (id, title); the slot then holds the last one's children.
    parents: Vec<(String, String)>,
    /// Entered from the main search through Tab: Esc out of the last parent returns there.
    from_main: bool,
    /// An action's answer listed like a mode (REF `action.choices`): title, no prefix, no query.
    choices: Option<String>,
    slot: Slot,
    /// Submit modes: the text the slot answers.
    answered: Option<String>,
    /// Entered by a shadowed prefix typed alone (`>l` beside `>le`): until a space starts the
    /// filter, a typed character goes back to the main search as `>l<char>`.
    glued: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Tool {
    prefix: String,
    title: String,
    description: String,
}

#[derive(Debug, Clone)]
enum Level {
    Main,
    Mode(Box<ModeLevel>),
    Help,
}

#[derive(Debug, Clone)]
struct PromptState {
    mode: usize,
    title: String,
    action: String,
    item: Option<String>,
    steps: Vec<PromptStep>,
    step: usize,
    /// Typed value per finished step (index = step).
    values: Vec<String>,
    error: Option<String>,
}

/// What a request was for.
#[derive(Debug, Clone)]
enum ReqKind {
    /// Main-search query for a main mode (slot in `main_slots`).
    MainQuery,
    /// The current mode level's query or children.
    LevelQuery,
    /// Enter / a listed action / a finished prompt; title for messages.
    Action { title: String },
}

#[derive(Debug, Clone)]
struct Req {
    mode: usize,
    kind: ReqKind,
}

/// What a listed row does.
#[derive(Debug, Clone)]
enum Target {
    Item {
        mode: usize,
        item: Box<Item>,
    },
    /// Index plus identity (recents and actions can reorder across a refresh).
    Recent(usize, String),
    Action(usize, String),
    /// Submit offer / help prefix row: enter the mode (with text).
    Enter {
        prefix: String,
        text: String,
    },
    Choice(String),
    Note,
}

#[derive(Debug, Clone)]
struct Entry {
    row: Row,
    target: Target,
}

impl Entry {
    /// Identity across a rebuild (selection keeping); `None`: not worth keeping.
    fn key(&self) -> Option<(u8, usize, String)> {
        match &self.target {
            Target::Item { mode, item } => Some((0, *mode, item.id.clone())),
            Target::Recent(_, id) => Some((1, 0, id.clone())),
            Target::Action(_, id) => Some((2, 0, id.clone())),
            Target::Enter { prefix, text } => Some((3, 0, format!("{prefix}\0{text}"))),
            Target::Choice(id) => Some((4, 0, id.clone())),
            Target::Note => None,
        }
    }
}

fn recent_ident(r: &Recent) -> String {
    format!(
        "{}\0{}\0{}\0{}",
        r.mode,
        r.item.as_deref().unwrap_or(""),
        r.action,
        r.url.as_deref().unwrap_or("")
    )
}

/// A query waiting for its mode's debounce.
#[derive(Debug, Clone)]
struct Due {
    at: Instant,
    mode: usize,
    main: bool,
}

/// The palette engine. Not thread-safe by itself; the daemon owns it on its UI thread.
pub struct Engine {
    modes: Vec<Box<dyn Mode>>,
    actions: Vec<GlobalAction>,
    tools: Vec<Tool>,
    engines: Vec<String>,
    recents: Recents,
    recents_path: Option<PathBuf>,
    tx: Sender<Answer>,
    /// Where new sinks send (default `tx`); the daemon relays to wake its shell.
    sink_tx: Sender<Answer>,
    rx: Receiver<Answer>,
    next_id: u64,
    /// The newest action request; answers to older ones only toast (REF `submitToken`).
    current_action: Option<u64>,
    /// The running action answered `set_query`: its plain `done` keeps the palette open.
    query_set: bool,
    /// `items{more:true}` chunks per action id.
    action_items: HashMap<u64, Vec<Item>>,
    reqs: HashMap<u64, Req>,
    ranker: Ranker,

    open: bool,
    text: String,
    cursor: usize,
    level: Level,
    prompt: Option<PromptState>,
    detail: Option<DetailView>,
    main_slots: BTreeMap<usize, Slot>,
    due: Vec<Due>,
    entries: Vec<Entry>,
    selected: usize,
    offset: usize,
    note: Option<String>,
    toast: Option<Toast>,
    out: Vec<Out>,
    /// Lane A / lane B state (plan palette-7 seams); read once those lanes land.
    #[allow(dead_code)]
    a: seam_a::AState,
    #[allow(dead_code)]
    b: seam_b::BState,
}

fn ellipsis_free(s: &str) -> &str {
    s.strip_suffix('…').unwrap_or(s)
}

fn hint_of(item: &Item) -> Option<String> {
    if item.children {
        Some("⇥ more".into())
    } else if !item.actions.is_empty() {
        None
    } else if item.url.is_some() {
        Some("↵ open".into())
    } else if item.copy.is_some() {
        Some("↵ copy".into())
    } else {
        None
    }
}

fn row_of(item: &Item) -> Row {
    Row {
        title: item.title.clone(),
        subtitle: item.subtitle.clone(),
        icon: item.icon.clone(),
        badge: item.badge.clone(),
        meter: item.meter.clone(),
        section: None,
        children: item.children,
        matched: Vec::new(),
        tone: None,
        hint: hint_of(item),
        note: false,
    }
}

fn plain_row(title: impl Into<String>, subtitle: Option<String>) -> Row {
    Row {
        title: title.into(),
        subtitle,
        ..Row::default()
    }
}

impl Engine {
    /// `recents_path` = `Paths::recents_file()`; `None` keeps recents in memory (tests, `query`).
    pub fn new(modes: Vec<Box<dyn Mode>>, recents_path: Option<PathBuf>) -> Engine {
        let (tx, rx) = channel();
        let recents = recents_path
            .as_deref()
            .map(Recents::load)
            .unwrap_or_default();
        let mut e = Engine {
            modes,
            actions: Vec::new(),
            tools: Vec::new(),
            engines: Vec::new(),
            recents,
            recents_path,
            sink_tx: tx.clone(),
            tx,
            rx,
            next_id: 0,
            current_action: None,
            query_set: false,
            action_items: HashMap::new(),
            reqs: HashMap::new(),
            ranker: Ranker::default(),
            open: false,
            text: String::new(),
            cursor: 0,
            level: Level::Main,
            prompt: None,
            detail: None,
            main_slots: BTreeMap::new(),
            due: Vec::new(),
            entries: Vec::new(),
            selected: 0,
            offset: 0,
            note: None,
            toast: None,
            out: Vec::new(),
            a: seam_a::AState::default(),
            b: seam_b::BState::default(),
        };
        e.rebuild();
        e
    }

    // ----- registry -------------------------------------------------------------------------

    /// Register a mode (plugin host, T3.1). A mode with the same id is replaced.
    pub fn add_mode(&mut self, mode: Box<dyn Mode>) {
        let id = mode.meta().id.clone();
        if let Some(i) = self.mode_index(&id) {
            self.modes[i] = mode;
        } else {
            self.modes.push(mode);
        }
        self.refilter_tools();
    }

    /// Drop a mode (plugin disabled). Leaves it first when it is the current level.
    pub fn remove_mode(&mut self, id: &str) {
        let Some(i) = self.mode_index(id) else { return };
        self.reset_view();
        self.modes.remove(i);
        self.reqs.clear();
        self.due.clear();
        self.main_slots.clear();
        self.refilter_tools();
        if self.open {
            self.query_main(true);
        }
        self.rebuild();
    }

    pub fn mode_index(&self, id: &str) -> Option<usize> {
        self.modes.iter().position(|m| m.meta().id == id)
    }

    pub fn metas(&self) -> Vec<ModeMeta> {
        self.modes.iter().map(|m| m.meta().clone()).collect()
    }

    pub fn set_actions(&mut self, actions: Vec<GlobalAction>) {
        self.actions = actions;
        self.rebuild();
    }

    /// Merged link lists (T1.2): tool prefixes for the parser and help, engine names for help;
    /// every mode gets `links_changed`.
    pub fn set_links(&mut self, links: &Links) {
        for m in &mut self.modes {
            m.links_changed(links);
        }
        self.engines = links.engines.iter().map(|e| e.name.clone()).collect();
        self.tools = links
            .tools
            .iter()
            .filter_map(|t| {
                let prefix = t.prefix.clone().filter(|p| !p.is_empty())?;
                Some(Tool {
                    prefix,
                    title: t.name.clone(),
                    description: t
                        .description
                        .clone()
                        .unwrap_or_else(|| format!("Opens {} with what is typed", t.name)),
                })
            })
            .collect();
        self.refilter_tools();
        self.rebuild();
    }

    fn refilter_tools(&mut self) {
        let claimed: Vec<String> = self.modes.iter().map(|m| m.meta().prefix.clone()).collect();
        self.tools.retain(|t| !claimed.contains(&t.prefix));
        let mut seen = Vec::new();
        self.tools.retain(|t| {
            let new = !seen.contains(&t.prefix);
            seen.push(t.prefix.clone());
            new
        });
    }

    fn prefixes(&self) -> Vec<String> {
        self.modes
            .iter()
            .map(|m| m.meta().prefix.clone())
            .filter(|p| !p.is_empty())
            .chain(self.tools.iter().map(|t| t.prefix.clone()))
            .collect()
    }

    pub fn recents(&self) -> &Recents {
        &self.recents
    }

    // ----- lifecycle ------------------------------------------------------------------------

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// `open <mode id>` (a moved id such as `kaihuman.usage` is first mapped by
    /// [`idmap::canonical`]): shows the palette inside that mode. `false` when no such mode.
    pub fn open_mode(&mut self, id: &str) -> bool {
        let Some(mode) = self.mode_index(idmap::canonical(id)) else {
            return false;
        };
        if !self.open {
            self.show();
        }
        self.enter_mode(mode, None, "");
        true
    }

    /// Opens on the main search, empty (REF `show`: starts outside any mode each time).
    pub fn show(&mut self) {
        self.open = true;
        self.reset_view();
        self.text.clear();
        self.cursor = 0;
        self.toast = None;
        self.query_main(true);
        self.rebuild();
    }

    /// Closing drops pending queries; the next `show` starts fresh.
    pub fn hide(&mut self) {
        self.open = false;
        self.due.clear();
        self.reqs
            .retain(|_, r| matches!(r.kind, ReqKind::Action { .. }));
        self.a_flush();
        self.b_reset();
        for m in &mut self.modes {
            m.closed();
        }
    }

    fn reset_view(&mut self) {
        // A debounced level query belongs to the level being left.
        self.due.retain(|d| d.main);
        self.level = Level::Main;
        self.prompt = None;
        self.detail = None;
        self.note = None;
        self.selected = 0;
        self.offset = 0;
    }

    /// Effects and other requests since the last call.
    pub fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    // ----- text input -----------------------------------------------------------------------

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The text may have several lines: free-text modes, and the text steps of their prompts.
    pub fn multiline(&self) -> bool {
        if self.detail.is_some() {
            return false;
        }
        if let Some(p) = &self.prompt {
            return p.steps[p.step].kind == StepKind::Text && self.modes[p.mode].meta().multiline;
        }
        matches!(&self.level, Level::Mode(l)
            if l.parents.is_empty() && l.choices.is_none() && self.modes[l.mode].meta().multiline)
    }

    /// Newlines stay where the text may have several lines, else they become spaces.
    fn lines(&self, s: &str) -> String {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        if self.multiline() && self.panel().is_none() {
            s
        } else {
            s.replace('\n', " ")
        }
    }

    /// Put the cursor at a char index (a front end that knows how the text wraps).
    pub fn set_cursor(&mut self, at: usize) {
        self.cursor = at.min(self.char_len());
    }

    /// Typed or pasted text at the cursor.
    pub fn insert(&mut self, s: &str) {
        let s = self.lines(s);
        if s.is_empty() || self.detail.is_some() || self.b_insert(&s) {
            return;
        }
        let at = self.byte_at(self.cursor);
        self.text.insert_str(at, &s);
        self.cursor += s.chars().count();
        self.on_text();
    }

    /// Replace the whole input (`open <query>`, `set_query`), as if typed.
    pub fn set_text(&mut self, s: &str) {
        self.text = self.lines(s);
        self.cursor = self.text.chars().count();
        self.on_text();
    }

    fn set_text_quiet(&mut self, s: &str) {
        self.text = s.to_string();
        self.cursor = self.text.chars().count();
    }

    fn byte_at(&self, char_idx: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_idx)
            .map(|(b, _)| b)
            .unwrap_or(self.text.len())
    }

    fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    fn delete_range(&mut self, from: usize, to: usize) {
        let (a, b) = (self.byte_at(from), self.byte_at(to));
        self.text.replace_range(a..b, "");
        self.cursor = from;
        self.on_text();
    }

    /// REF `input` listener.
    fn on_text(&mut self) {
        self.toast = None;
        if self.prompt.is_some() {
            if let Some(p) = &mut self.prompt {
                p.error = None;
            }
            if self.a_prompt_text() {
                return;
            }
            self.selected = 0;
            self.rebuild();
            return;
        }
        if matches!(self.level, Level::Main) {
            if let Some(r) = self.a_rewrite(&self.text) {
                self.text = r.text;
                self.cursor = self.char_len();
            }
            let prefixes = self.prefixes();
            let refs: Vec<&str> = prefixes.iter().map(String::as_str).collect();
            match prefix::parse(&self.text, &refs) {
                Some(Parsed::Mode {
                    prefix,
                    rest,
                    glued,
                }) => {
                    let (p, r) = (prefix.to_string(), rest.to_string());
                    self.enter_prefix(&p, &r);
                    if let Level::Mode(l) = &mut self.level {
                        l.glued = glued;
                    }
                    return;
                }
                Some(Parsed::Help { rest }) => {
                    let r = rest.to_string();
                    self.enter_help(&r);
                    return;
                }
                None => {}
            }
        }
        if self.unglue() {
            return;
        }
        self.selected = 0;
        self.offset = 0;
        self.note = None;
        if self.text.starts_with(char::is_whitespace) && matches!(self.level, Level::Mode(_)) {
            let before = self.char_len();
            self.text = self.text.trim_start().to_string();
            let trimmed = before - self.char_len();
            self.cursor = self.cursor.saturating_sub(trimmed).min(self.char_len());
        }
        let empty = self.text.trim().is_empty();
        let mode_flags = match &self.level {
            Level::Mode(l) => {
                let m = self.modes[l.mode].meta();
                Some((
                    l.choices.is_some() || !l.parents.is_empty(),
                    m.submit,
                    m.history,
                ))
            }
            _ => None,
        };
        match mode_flags {
            None if matches!(self.level, Level::Main) => self.query_main(false),
            None => {}
            Some((true, _, _)) => {} // local filter only
            Some((false, true, history)) => {
                if let Level::Mode(l) = &mut self.level {
                    l.slot = Slot::default();
                    l.answered = None;
                }
                if empty && history {
                    self.query_level(false);
                }
            }
            Some((false, false, _)) => self.schedule_level(),
        }
        self.rebuild();
    }

    // ----- keys -----------------------------------------------------------------------------

    /// One non-text key. Returns whether it was used (the front end may handle the rest).
    pub fn key(&mut self, k: PaletteKey) -> bool {
        let used = self.command(keys::command(k));
        self.rebuild();
        used
    }

    fn command(&mut self, c: Command) -> bool {
        if let Some(used) = self.b_key(c) {
            return used;
        }
        if self.detail.is_some() {
            if c == Command::Back {
                self.detail = None;
                return true;
            }
            return false;
        }
        let empty = self.text.is_empty();
        match c {
            Command::Back => self.back(),
            Command::Move(d) => {
                let n = self.selectable();
                self.selected = window::step(self.selected, d, n);
            }
            Command::Page(d) => {
                let n = self.selectable();
                self.selected = window::page(self.selected, d * ROWS as isize, n);
            }
            Command::Enter => self.enter(),
            Command::Tab => {
                if !self.open_children() && self.prompt.is_some() {
                    return false;
                }
            }
            Command::Right if self.cursor == self.char_len() && self.prompt.is_none() => {
                if !self.open_children() {
                    return false;
                }
            }
            Command::Right => self.cursor = (self.cursor + 1).min(self.char_len()),
            Command::Left if empty && self.in_children() => self.back(),
            Command::Left => self.cursor = self.cursor.saturating_sub(1),
            Command::Backspace if empty && self.prompt.is_none() => self.leave_with_prefix(),
            Command::Backspace => {
                if self.cursor > 0 {
                    self.delete_range(self.cursor - 1, self.cursor);
                }
            }
            Command::BackspaceWord => {
                if self.cursor == 0 {
                    return empty && self.prompt.is_none() && {
                        self.leave_with_prefix();
                        true
                    };
                }
                let chars: Vec<char> = self.text.chars().collect();
                let mut i = self.cursor;
                while i > 0 && chars[i - 1].is_whitespace() {
                    i -= 1;
                }
                while i > 0 && !chars[i - 1].is_whitespace() {
                    i -= 1;
                }
                self.delete_range(i, self.cursor);
            }
            Command::Delete => {
                if self.cursor < self.char_len() {
                    self.delete_range(self.cursor, self.cursor + 1);
                }
            }
            Command::WordLeft => self.cursor = self.word_left(),
            Command::WordRight => self.cursor = self.word_right(),
            Command::DeleteWord => {
                let end = self.word_right();
                if end > self.cursor {
                    self.delete_range(self.cursor, end);
                }
            }
            // The start and the end of the line (without newlines: of the text).
            Command::Home => {
                let at = self.byte_at(self.cursor);
                let start = self.text[..at].rfind('\n').map_or(0, |i| i + 1);
                self.cursor = self.text[..start].chars().count();
            }
            Command::End => {
                let at = self.byte_at(self.cursor);
                let rest = self.text[at..].split('\n').next().unwrap_or_default();
                self.cursor += rest.chars().count();
            }
            Command::NewLine(_) if self.multiline() => self.insert("\n"),
            Command::NewLine(k) | Command::Shortcut(k) => {
                // Item action keys first; lane A gets the keys nothing used (Alt+1..9, pin).
                return self.shortcut(k) || self.a_key(Command::Shortcut(k)).unwrap_or(false);
            }
        }
        true
    }

    /// Start of the word before the cursor (spaces skipped first).
    fn word_left(&self) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor.min(chars.len());
        while i > 0 && chars[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !chars[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    /// End of the word after the cursor (spaces skipped first).
    fn word_right(&self) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor.min(chars.len());
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        i
    }

    /// Mouse: choose the `row`-th drawn row (REF mousedown = `choose(position)`). `false`
    /// when there is no such row.
    pub fn click(&mut self, row: usize) -> bool {
        if self.detail.is_some() {
            return false;
        }
        let i = self.offset + row;
        if row >= ROWS || i >= self.entries.len() {
            return false;
        }
        self.selected = i;
        if self.prompt.is_some() {
            self.enter();
        } else {
            // The clicked row itself, even in a submit mode with unsubmitted text.
            self.toast = None;
            let t = self.entries[i].target.clone();
            self.choose(t);
        }
        self.rebuild();
        true
    }

    fn in_children(&self) -> bool {
        matches!(&self.level, Level::Mode(l) if !l.parents.is_empty())
    }

    fn selectable(&self) -> usize {
        self.entries.len()
    }

    /// REF `back`: a field, the detail, a child list, a mode — then close.
    fn back(&mut self) {
        self.toast = None;
        self.note = None;
        if let Some(p) = &mut self.prompt {
            if p.step > 0 {
                p.step -= 1;
                let prev = p.values.pop().unwrap_or_default();
                p.error = None;
                self.set_text_quiet(&prev);
            } else {
                self.prompt = None;
                self.set_text_quiet("");
            }
            self.selected = 0;
            return;
        }
        self.selected = 0;
        self.offset = 0;
        match &mut self.level {
            Level::Main => {
                self.out.push(Out::Hide);
                self.hide();
            }
            Level::Help => {
                self.level = Level::Main;
                self.set_text_quiet("");
                self.query_main(false);
            }
            Level::Mode(l) => {
                if !l.parents.is_empty() {
                    l.parents.pop();
                    if l.parents.is_empty() && l.from_main {
                        self.level = Level::Main;
                        self.set_text_quiet("");
                        self.query_main(false);
                        return;
                    }
                    self.set_text_quiet("");
                    if self.in_children() {
                        self.query_children();
                    } else {
                        self.back_to_level();
                    }
                } else {
                    self.level = Level::Main;
                    self.set_text_quiet("");
                    self.query_main(false);
                }
            }
        }
    }

    /// Out of a child list into the mode itself: a submit mode shows its answer again (the text
    /// it answered back in the input); others query the empty text.
    fn back_to_level(&mut self) {
        let Level::Mode(l) = &self.level else { return };
        let (submit, history) = {
            let m = self.modes[l.mode].meta();
            (m.submit, m.history)
        };
        match l.answered.clone() {
            Some(q) if submit => {
                self.set_text_quiet(&q);
                self.query_level(true);
            }
            _ if submit => {
                if let Level::Mode(l) = &mut self.level {
                    l.slot = Slot::default();
                }
                if history {
                    self.query_level(false);
                }
            }
            _ => self.query_level(false),
        }
    }

    /// A glued mode (see `ModeLevel::glued`): a leading space keeps it (the filter starts), any
    /// other text goes back to the main search as `>prefix<text>`. Returns whether it left.
    fn unglue(&mut self) -> bool {
        let Level::Mode(l) = &mut self.level else {
            return false;
        };
        if !l.glued || self.text.is_empty() {
            return false;
        }
        l.glued = false;
        if self.text.starts_with(char::is_whitespace) {
            return false;
        }
        let p = match &l.tool {
            Some(t) => t.prefix.clone(),
            None => self.modes[l.mode].meta().prefix.clone(),
        };
        let typed = format!("{MODE_MARK}{p}{}", self.text);
        self.back();
        if !matches!(self.level, Level::Main) {
            return false;
        }
        self.set_text(&typed);
        true
    }

    /// Backspace on an empty input: leave the mode and give its prefix back (REF). A child list
    /// steps back out instead; choices give nothing back.
    fn leave_with_prefix(&mut self) {
        let typed = match &self.level {
            Level::Main => return,
            Level::Help => HELP_PREFIX.to_string(),
            Level::Mode(l) if !l.parents.is_empty() => {
                self.back();
                return;
            }
            Level::Mode(l) if l.choices.is_some() => String::new(),
            Level::Mode(l) => match &l.tool {
                Some(t) => format!("{MODE_MARK}{}", t.prefix),
                None => format!("{MODE_MARK}{}", self.modes[l.mode].meta().prefix),
            },
        };
        self.back();
        // Typed back, not parsed: `>b` stays plain text until something more is typed.
        self.set_text_quiet(&typed);
        if matches!(self.level, Level::Main) {
            self.query_main(false);
        }
    }

    // ----- entering levels ------------------------------------------------------------------

    fn enter_prefix(&mut self, p: &str, rest: &str) {
        if let Some(t) = self.tools.iter().find(|t| t.prefix == p).cloned() {
            if let Some(mode) = self.mode_index(TOOLS) {
                self.enter_mode(mode, Some(t), rest);
            }
            return;
        }
        if let Some(mode) = self.modes.iter().position(|m| m.meta().prefix == p) {
            self.enter_mode(mode, None, rest);
        }
    }

    fn enter_mode(&mut self, mode: usize, tool: Option<Tool>, rest: &str) {
        self.reset_view();
        self.main_slots.clear();
        self.level = Level::Mode(Box::new(ModeLevel {
            mode,
            tool,
            parents: Vec::new(),
            from_main: false,
            choices: None,
            slot: Slot::default(),
            answered: None,
            glued: false,
        }));
        self.set_text_quiet(rest.trim_start());
        let meta = self.modes[mode].meta().clone();
        if meta.submit {
            if !self.text.trim().is_empty() {
                self.query_level(true);
            } else if meta.history {
                self.query_level(false);
            }
        } else {
            self.query_level(false);
        }
        self.rebuild();
    }

    fn enter_help(&mut self, rest: &str) {
        self.reset_view();
        self.main_slots.clear();
        self.level = Level::Help;
        self.set_text_quiet(rest);
        self.rebuild();
    }

    fn enter_choices(&mut self, mode: usize, title: String, items: Vec<Item>) {
        self.reset_view();
        self.level = Level::Mode(Box::new(ModeLevel {
            mode,
            tool: None,
            parents: Vec::new(),
            from_main: false,
            choices: Some(title),
            slot: Slot::fixed(items),
            answered: None,
            glued: false,
        }));
        self.set_text_quiet("");
    }

    // ----- requests -------------------------------------------------------------------------

    fn new_id(&mut self, mode: usize, kind: ReqKind) -> u64 {
        self.next_id += 1;
        self.reqs.insert(self.next_id, Req { mode, kind });
        self.next_id
    }

    fn query_text(&self, tool: Option<&Tool>) -> String {
        let t = self.text.trim();
        match tool {
            Some(tool) => format!("{} {t}", tool.prefix),
            None => t.to_string(),
        }
    }

    /// Query every main mode for the main search (debounced per mode; `now` ignores debounce).
    fn query_main(&mut self, now: bool) {
        self.due.retain(|d| !d.main);
        let mains: Vec<(usize, u32)> = self
            .modes
            .iter()
            .enumerate()
            .filter(|(_, m)| m.meta().main)
            .map(|(i, m)| (i, m.meta().debounce_ms))
            .collect();
        for (i, debounce) in mains {
            if debounce == 0 || now {
                self.send_main_query(i);
            } else {
                self.main_slots.entry(i).or_default();
                self.due.push(Due {
                    at: Instant::now() + Duration::from_millis(debounce.into()),
                    mode: i,
                    main: true,
                });
            }
        }
        self.pump_quiet();
    }

    fn send_main_query(&mut self, mode: usize) {
        let id = self.new_id(mode, ReqKind::MainQuery);
        // Keep the old rows until the new ones arrive (no flicker), but tie the slot to `id`.
        let slot = self.main_slots.entry(mode).or_default();
        let old = std::mem::replace(&mut slot.id, id);
        // The host drops the replaced query's late answer: forget it here too.
        self.reqs.remove(&old);
        slot.done = false;
        slot.placeholder = !slot.items.is_empty();
        let q = Query {
            id,
            text: self.text.trim().to_string(),
            submit: false,
            main: true,
        };
        let sink = Sink::new(id, self.modes[mode].meta().id.clone(), self.sink_tx.clone());
        self.modes[mode].query(&q, sink);
    }

    fn schedule_level(&mut self) {
        let Level::Mode(l) = &self.level else { return };
        let debounce = self.modes[l.mode].meta().debounce_ms;
        let mode = l.mode;
        self.due.retain(|d| d.main);
        if debounce == 0 {
            self.query_level(false);
        } else {
            self.due.push(Due {
                at: Instant::now() + Duration::from_millis(debounce.into()),
                mode,
                main: false,
            });
        }
    }

    fn query_level(&mut self, submit: bool) {
        let Level::Mode(l) = &self.level else { return };
        let (mode, tool) = (l.mode, l.tool.clone());
        let text = self.query_text(tool.as_ref());
        let id = self.new_id(mode, ReqKind::LevelQuery);
        if let Level::Mode(l) = &mut self.level {
            self.reqs.remove(&l.slot.id);
            let keep = std::mem::take(&mut l.slot.items);
            l.slot = Slot::waiting(id);
            if !submit {
                l.slot.placeholder = !keep.is_empty();
                l.slot.items = keep;
            }
            if submit {
                l.answered = Some(self.text.trim().to_string());
            }
        }
        if submit {
            self.note = Some(format!("{}…", self.modes[mode].meta().title));
        }
        let q = Query {
            id,
            text,
            submit,
            main: false,
        };
        let sink = Sink::new(id, self.modes[mode].meta().id.clone(), self.sink_tx.clone());
        self.modes[mode].query(&q, sink);
        self.pump_quiet();
    }

    fn query_children(&mut self) {
        let Level::Mode(l) = &self.level else { return };
        let Some((item, _)) = l.parents.last().cloned() else {
            return;
        };
        let mode = l.mode;
        let id = self.new_id(mode, ReqKind::LevelQuery);
        if let Level::Mode(l) = &mut self.level {
            self.reqs.remove(&l.slot.id);
            l.slot = Slot::waiting(id);
        }
        let sink = Sink::new(id, self.modes[mode].meta().id.clone(), self.sink_tx.clone());
        self.modes[mode].children(&item, sink);
        self.pump_quiet();
    }

    fn send_action(&mut self, mode: usize, title: String, a: ActionReq) {
        let id = self.new_id(
            mode,
            ReqKind::Action {
                title: title.clone(),
            },
        );
        let req = ActionReq { id, ..a };
        self.current_action = Some(id);
        self.query_set = false;
        self.note = Some(format!("{}…", ellipsis_free(&title)));
        let sink = Sink::new(id, self.modes[mode].meta().id.clone(), self.sink_tx.clone());
        self.modes[mode].action(&req, sink);
        self.pump_quiet();
    }

    /// Queries whose debounce elapsed by `now`.
    pub fn poll_at(&mut self, now: Instant) {
        let (ready, wait): (Vec<Due>, Vec<Due>) = std::mem::take(&mut self.due)
            .into_iter()
            .partition(|d| d.at <= now);
        self.due = wait;
        for d in ready {
            if d.main {
                if matches!(self.level, Level::Main) {
                    self.send_main_query(d.mode);
                }
            } else if matches!(&self.level, Level::Mode(l)
                if l.mode == d.mode && l.parents.is_empty() && l.choices.is_none())
            {
                self.query_level(false);
            }
        }
        self.b_poll(now);
        self.pump();
    }

    pub fn poll(&mut self) {
        self.poll_at(Instant::now());
    }

    /// When the next debounced query is due.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.due.iter().map(|d| d.at).chain(self.b_deadline()).min()
    }

    /// Requests still waiting for a terminal message (plus debounced ones).
    pub fn pending(&self) -> usize {
        self.reqs.len() + self.due.len()
    }

    /// Block until nothing is pending or `timeout` passes (`magic palette query`).
    pub fn settle(&mut self, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        loop {
            self.poll();
            if self.pending() == 0 {
                return true;
            }
            let now = Instant::now();
            if now >= end {
                return false;
            }
            let wait = self
                .next_deadline()
                .unwrap_or(end)
                .min(end)
                .saturating_duration_since(now)
                .max(Duration::from_millis(1));
            if let Ok(a) = self.rx.recv_timeout(wait) {
                let keep = self.kept();
                self.apply(a);
                self.rebuild_keeping(keep);
            }
        }
    }

    // ----- answers --------------------------------------------------------------------------

    /// Apply every answer that arrived. Returns whether anything changed.
    pub fn pump(&mut self) -> bool {
        let keep = self.kept();
        let mut any = false;
        while let Ok(a) = self.rx.try_recv() {
            self.apply(a);
            any = true;
        }
        if any {
            self.rebuild_keeping(keep);
        }
        any
    }

    fn pump_quiet(&mut self) {
        while let Ok(a) = self.rx.try_recv() {
            self.apply(a);
        }
    }

    /// Feed one answer from outside (the plugin host, when it routes its own channel).
    pub fn answer(&mut self, a: Answer) {
        let keep = self.kept();
        self.apply(a);
        self.rebuild_keeping(keep);
    }

    /// The selected row's identity when the user moved there (row 0 = untouched: it follows
    /// the best match).
    fn kept(&self) -> Option<(u8, usize, String)> {
        (self.selected > 0)
            .then(|| self.entries.get(self.selected).and_then(Entry::key))
            .flatten()
    }

    /// Rebuild after answers; a row the user moved to stays selected wherever the refresh puts
    /// it (no row jumping under the cursor).
    fn rebuild_keeping(&mut self, keep: Option<(u8, usize, String)>) {
        self.rebuild();
        if let Some(k) = keep
            && let Some(i) = self
                .entries
                .iter()
                .position(|e| e.key().as_ref() == Some(&k))
            && i != self.selected
        {
            self.selected = i;
            self.offset = window::scroll(self.offset, i, self.entries.len(), ROWS);
            self.highlight_window();
        }
    }

    /// Send new requests' answers to `tx` instead of the engine's own channel; the owner then
    /// feeds them back with [`Engine::answer`] (the daemon relays to wake its event loop).
    pub fn set_sink_sender(&mut self, tx: Sender<Answer>) {
        self.sink_tx = tx;
    }

    /// A sender for answers, for the plugin host.
    pub fn sender(&self) -> Sender<Answer> {
        self.tx.clone()
    }

    fn apply(&mut self, a: Answer) {
        let msg = a.msg;
        if let PluginMsg::Preview { id, .. } = &msg {
            let id = *id;
            return self.b_preview_answer(id, msg);
        }
        if msg.is_terminal()
            && let Some(id) = msg.id()
            && self.b_preview_failed(id)
        {
            return;
        }
        match msg {
            PluginMsg::Effect { rid, effect } => return self.effect(a.mode, rid, effect),
            PluginMsg::Editor { .. } => {
                self.out.push(Out::Editor { mode: a.mode, msg });
                return;
            }
            PluginMsg::Ready { .. } | PluginMsg::CliOut { .. } => return,
            _ => {}
        }
        let Some(id) = msg.id() else {
            // id-less error: show it.
            if let PluginMsg::Error { message, .. } = msg {
                self.toast = Some(Toast {
                    text: message,
                    tone: Tone::Bad,
                });
            }
            return;
        };
        let terminal = msg.is_terminal();
        let Some(req) = self.reqs.get(&id).cloned() else {
            return; // stale or unknown
        };
        if terminal {
            self.reqs.remove(&id);
        }
        match req.kind {
            ReqKind::MainQuery => {
                if let Some(slot) = self.main_slots.get_mut(&req.mode)
                    && slot.id == id
                {
                    slot.apply(msg);
                }
            }
            ReqKind::LevelQuery => {
                let Level::Mode(l) = &mut self.level else {
                    return;
                };
                if l.slot.id != id {
                    return;
                }
                let submit = self.modes[l.mode].meta().submit && l.parents.is_empty();
                l.slot.apply(msg);
                if submit && l.slot.done && l.answered.is_some() {
                    self.note = if l.slot.items.is_empty() && l.slot.error.is_none() {
                        Some("Nothing came back".into())
                    } else {
                        None
                    };
                }
            }
            ReqKind::Action { title } => {
                // Chunks (`more:true`) collect until the terminal message.
                let msg = match msg {
                    PluginMsg::Items {
                        id,
                        items,
                        more,
                        replace,
                        empty_text,
                    } => {
                        let acc = self.action_items.entry(id).or_default();
                        if replace {
                            acc.clear();
                        }
                        acc.extend(items);
                        if more {
                            return;
                        }
                        let items = self.action_items.remove(&id).unwrap_or_default();
                        PluginMsg::Items {
                            id,
                            items,
                            more,
                            replace: true,
                            empty_text,
                        }
                    }
                    m => m,
                };
                if self.current_action == Some(id) {
                    self.current_action = None;
                    self.action_answer(req.mode, title, msg);
                } else {
                    // Superseded by a newer action: only its outcome as a toast.
                    match msg {
                        PluginMsg::Done { toast: Some(t), .. } => {
                            self.toast = Some(Toast {
                                text: t,
                                tone: Tone::Ok,
                            })
                        }
                        PluginMsg::Error { message, .. } => {
                            self.toast = Some(Toast {
                                text: message,
                                tone: Tone::Bad,
                            })
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn action_answer(&mut self, mode: usize, title: String, msg: PluginMsg) {
        match msg {
            PluginMsg::Items { items, more, .. } => {
                if more {
                    return;
                }
                self.note = None;
                if items.is_empty() {
                    self.toast = Some(Toast {
                        text: "Nothing came back".into(),
                        tone: Tone::Info,
                    });
                } else {
                    self.enter_choices(mode, title, items);
                }
            }
            PluginMsg::Prompt {
                title,
                action,
                item,
                steps,
                ..
            } => {
                self.note = None;
                if steps.is_empty() {
                    let a = ActionReq {
                        id: 0,
                        action,
                        item,
                        inputs: BTreeMap::new(),
                    };
                    self.send_action(mode, title, a);
                    return;
                }
                let first = steps[0].value.clone().unwrap_or_default();
                self.prompt = Some(PromptState {
                    mode,
                    title,
                    action,
                    item,
                    steps,
                    step: 0,
                    values: Vec::new(),
                    error: None,
                });
                self.set_text_quiet(&first);
                self.selected = 0;
            }
            PluginMsg::Detail {
                title,
                text,
                format,
                ..
            } => {
                self.note = None;
                self.detail = Some(DetailView {
                    title,
                    text,
                    format,
                });
            }
            PluginMsg::Done { toast, .. } => {
                self.note = None;
                match toast {
                    Some(t) => {
                        self.toast = Some(Toast {
                            text: t,
                            tone: Tone::Ok,
                        });
                        // The action may have changed what the list shows (REF reloads).
                        self.requery();
                    }
                    // the action put new text into the input: stay to show what it finds
                    None if std::mem::take(&mut self.query_set) => {}
                    None => {
                        self.out.push(Out::Hide);
                        self.hide();
                    }
                }
            }
            PluginMsg::Error { message, .. } => {
                self.note = None;
                self.toast = Some(Toast {
                    text: if message.is_empty() {
                        format!("{} failed", ellipsis_free(&title))
                    } else {
                        message
                    },
                    tone: Tone::Bad,
                });
            }
            _ => {}
        }
    }

    fn effect(&mut self, mode: String, rid: Option<String>, effect: Effect) {
        let handled = matches!(
            effect,
            Effect::Hide
                | Effect::SetQuery { .. }
                | Effect::OpenView { .. }
                | Effect::Refresh { .. }
        );
        if handled && let Some(rid) = &rid {
            self.out.push(Out::EffectResult {
                mode: mode.clone(),
                rid: rid.clone(),
            });
        }
        match effect {
            Effect::Hide => {
                self.out.push(Out::Hide);
                self.hide();
            }
            Effect::SetQuery { text } => {
                self.query_set = self.current_action.is_some();
                self.set_text(&text);
                // Parity G5 (REF `submitMode`): text a submit mode sets for itself (a history
                // row) is submitted at once, not left for a second Enter.
                if let Level::Mode(l) = &self.level
                    && l.parents.is_empty()
                    && l.choices.is_none()
                    && self.modes[l.mode].meta().submit
                    && self.modes[l.mode].meta().id == mode
                    && !self.text.trim().is_empty()
                {
                    self.query_level(true);
                }
            }
            Effect::OpenView { view } => self.out.push(Out::OpenView { view }),
            Effect::Refresh { mode: m } => {
                let current = match &self.level {
                    Level::Mode(l) => Some(l.mode),
                    _ => None,
                };
                if let Some(i) = self.mode_index(&m) {
                    if current == Some(i) {
                        self.requery();
                    } else if matches!(self.level, Level::Main) && self.modes[i].meta().main {
                        self.send_main_query(i);
                    }
                }
            }
            effect => self.out.push(Out::Effect { mode, rid, effect }),
        }
    }

    fn requery(&mut self) {
        match &self.level {
            Level::Main => self.query_main(true),
            Level::Mode(l) if l.choices.is_some() => {}
            Level::Mode(l) if !l.parents.is_empty() => self.query_children(),
            Level::Mode(l) => {
                let submit = self.modes[l.mode].meta().submit;
                if !submit || l.answered.is_some() {
                    self.query_level(submit);
                }
            }
            Level::Help => {}
        }
    }

    // ----- choosing -------------------------------------------------------------------------

    fn enter(&mut self) {
        self.toast = None;
        if self.prompt.is_some() {
            self.prompt_enter();
            return;
        }
        // A submit mode with new text submits it first (REF).
        if let Level::Mode(l) = &self.level
            && l.parents.is_empty()
            && l.choices.is_none()
            && self.modes[l.mode].meta().submit
        {
            let q = self.text.trim().to_string();
            if !q.is_empty() && l.answered.as_deref() != Some(&q) {
                self.query_level(true);
                return;
            }
        }
        let Some(e) = self.entries.get(self.selected).cloned() else {
            return;
        };
        self.choose(e.target);
    }

    fn choose(&mut self, t: Target) {
        match t {
            Target::Note | Target::Choice(_) => {}
            Target::Enter { prefix, text } => {
                if prefix == HELP_PREFIX.to_string() {
                    self.enter_help(&text);
                } else {
                    self.enter_prefix(&prefix, &text);
                }
            }
            Target::Action(i, _) => {
                let Some(a) = self.actions.get(i).cloned() else {
                    return;
                };
                self.run_global(&a);
            }
            Target::Recent(i, _) => {
                let Some(r) = self.recents.global.get(i).cloned() else {
                    return;
                };
                if self.a_recent(&r) {
                    return;
                }
                self.recents.remember(r.clone());
                self.save_recents();
                if let Some(url) = r.url {
                    self.out.push(Out::Effect {
                        mode: r.mode,
                        rid: None,
                        effect: Effect::OpenUrl { url },
                    });
                    self.out.push(Out::Hide);
                    self.hide();
                    return;
                }
                match self.mode_index(&r.mode) {
                    Some(m) => {
                        let a = ActionReq {
                            id: 0,
                            action: r.action,
                            item: r.item,
                            inputs: BTreeMap::new(),
                        };
                        self.send_action(m, r.title, a);
                    }
                    None => {
                        self.toast = Some(Toast {
                            text: "That action is no longer available".into(),
                            tone: Tone::Warn,
                        })
                    }
                }
            }
            Target::Item { mode, item } => self.choose_item(mode, *item),
        }
    }

    fn run_global(&mut self, a: &GlobalAction) {
        let Some(m) = self.mode_index(&a.mode) else {
            self.toast = Some(Toast {
                text: "That action is no longer available".into(),
                tone: Tone::Warn,
            });
            return;
        };
        self.recents.remember(Recent {
            mode: a.mode.clone(),
            item: None,
            action: a.id.clone(),
            title: a.title.clone(),
            subtitle: a.subtitle.clone(),
            url: None,
        });
        self.save_recents();
        if !matches!(self.level, Level::Main) {
            self.level = Level::Main;
            self.set_text_quiet("");
        }
        let req = ActionReq {
            id: 0,
            action: a.id.clone(),
            item: None,
            inputs: BTreeMap::new(),
        };
        self.send_action(m, a.title.clone(), req);
    }

    /// REF `chooseItem`: remember, then url → open + hide, copy → copy + hide, else ask the mode.
    fn choose_item(&mut self, mode: usize, item: Item) {
        if self.a_confirm(mode, &item, "default") {
            return;
        }
        let children_only =
            item.children && item.url.is_none() && item.copy.is_none() && item.actions.is_empty();
        let meta = self.modes[mode].meta().clone();
        let in_mode =
            matches!(&self.level, Level::Mode(l) if l.mode == mode && l.choices.is_none());
        if in_mode && !children_only && meta.recents {
            self.recents.remember_in_mode(&meta.id, &item.id);
        }
        if item.host_enter() {
            if let Some(url) = item.url.clone() {
                let r = Recent {
                    mode: meta.id.clone(),
                    item: Some(item.id.clone()),
                    action: "default".into(),
                    title: item.title.clone(),
                    subtitle: item.subtitle.clone(),
                    url: Some(url.clone()),
                };
                // Parity G2: a link tool keeps the terms it opened (`tool:<prefix>:<term>`).
                if meta.id == TOOLS
                    && let Some((p, term)) = item
                        .id
                        .strip_prefix("tool:")
                        .and_then(|r| r.split_once(':'))
                    && !term.trim().is_empty()
                {
                    self.recents.remember_tool(p, r.clone());
                }
                self.recents.remember(r);
                self.save_recents();
                self.out.push(Out::Effect {
                    mode: meta.id,
                    rid: None,
                    effect: Effect::OpenUrl { url },
                });
            } else if let Some(text) = item.copy.clone() {
                self.save_recents();
                self.out.push(Out::Effect {
                    mode: meta.id,
                    rid: None,
                    effect: Effect::Copy {
                        text,
                        keep: false,
                        secret: false,
                    },
                });
            }
            self.a_chosen(mode, &item);
            self.out.push(Out::Hide);
            self.hide();
            return;
        }
        if children_only {
            self.open_children_of(mode, item);
            return;
        }
        if item.recent {
            self.recents.remember(Recent {
                mode: meta.id.clone(),
                item: Some(item.id.clone()),
                action: "default".into(),
                title: item.title.clone(),
                subtitle: item.subtitle.clone(),
                url: None,
            });
        }
        self.save_recents();
        let a = ActionReq {
            id: 0,
            action: "default".into(),
            item: Some(item.id.clone()),
            inputs: BTreeMap::new(),
        };
        // Before the dispatch only because `send_action` takes the title by value.
        self.a_chosen(mode, &item);
        self.send_action(mode, item.title, a);
    }

    /// A modified key: the selected item's action with that `key`.
    fn shortcut(&mut self, k: PaletteKey) -> bool {
        if self.prompt.is_some() {
            return false;
        }
        let Some(Entry {
            target: Target::Item { mode, item },
            ..
        }) = self.entries.get(self.selected).cloned()
        else {
            return false;
        };
        let want = k.to_string();
        let Some(act) = item.actions.iter().find(|a| {
            a.key
                .as_deref()
                .and_then(|s| s.parse::<PaletteKey>().ok())
                .map(|p| p.to_string())
                == Some(want.clone())
        }) else {
            return false;
        };
        let a = ActionReq {
            id: 0,
            action: act.id.clone(),
            item: Some(item.id.clone()),
            inputs: BTreeMap::new(),
        };
        let title = act.title.clone();
        if self.a_confirm(mode, &item, &a.action) {
            return true;
        }
        self.a_chosen(mode, &item);
        self.send_action(mode, title, a);
        true
    }

    fn open_children(&mut self) -> bool {
        if self.prompt.is_some() {
            return false;
        }
        let Some(Entry {
            target: Target::Item { mode, item },
            ..
        }) = self.entries.get(self.selected).cloned()
        else {
            return false;
        };
        if !item.children {
            return false;
        }
        self.open_children_of(mode, *item);
        true
    }

    fn open_children_of(&mut self, mode: usize, item: Item) {
        let parent = (item.id.clone(), item.title.clone());
        match &mut self.level {
            Level::Mode(l) if l.mode == mode && l.choices.is_none() => l.parents.push(parent),
            _ => {
                self.level = Level::Mode(Box::new(ModeLevel {
                    mode,
                    tool: None,
                    parents: vec![parent],
                    from_main: true,
                    choices: None,
                    slot: Slot::default(),
                    answered: None,
                    glued: false,
                }));
            }
        }
        self.selected = 0;
        self.offset = 0;
        self.note = None;
        self.set_text_quiet("");
        self.query_children();
    }

    // ----- prompt ---------------------------------------------------------------------------

    fn prompt_enter(&mut self) {
        let text = self.text.clone();
        let choice = match self.entries.get(self.selected) {
            Some(Entry {
                target: Target::Choice(id),
                ..
            }) => Some(id.clone()),
            _ => None,
        };
        let Some(p) = &mut self.prompt else { return };
        let step = &p.steps[p.step];
        let value = match step.kind {
            StepKind::Masked => text,
            StepKind::Text => text.trim().to_string(),
            StepKind::Confirm => {
                let word = step.word.clone().unwrap_or_default();
                if text.trim() != word {
                    p.error = Some(format!("Type “{word}” to confirm"));
                    return;
                }
                word
            }
            StepKind::Choice => match choice {
                Some(id) => id,
                None => {
                    p.error = Some("Choose one of the entries".into());
                    return;
                }
            },
        };
        p.values.push(value);
        p.error = None;
        p.step += 1;
        if p.step < p.steps.len() {
            let next = p.steps[p.step].value.clone().unwrap_or_default();
            self.set_text_quiet(&next);
            self.selected = 0;
            return;
        }
        let Some(p) = self.prompt.take() else { return };
        if self.a_prompt_done(&p) {
            return;
        }
        let inputs: BTreeMap<String, String> = p
            .steps
            .iter()
            .map(|s| s.name.clone())
            .zip(p.values)
            .collect();
        self.set_text_quiet("");
        self.selected = 0;
        let a = ActionReq {
            id: 0,
            action: p.action,
            item: p.item,
            inputs,
        };
        self.send_action(p.mode, p.title, a);
    }

    // ----- rows -----------------------------------------------------------------------------

    fn save_recents(&self) {
        if let Some(p) = &self.recents_path {
            let _ = self.recents.save(p);
        }
    }

    fn push_section(&mut self, label: &str, rows: Vec<Entry>) {
        let mut first = true;
        let last_section = self
            .entries
            .iter()
            .rev()
            .find_map(|e| e.row.section.clone());
        let mut current = last_section;
        for mut e in rows {
            let sec = e.row.section.take().unwrap_or_else(|| label.to_string());
            if first || current.as_deref() != Some(&sec) {
                e.row.section = Some(sec.clone());
                current = Some(sec);
            }
            first = false;
            self.entries.push(e);
        }
    }

    /// Ranked rows for a slot's items, with highlights and sections from `item.section`.
    fn item_entries(&mut self, mode: usize, items: &[Item], query: &str) -> Vec<Entry> {
        let bonus: Vec<f32> = items.iter().map(|i| self.a_bonus(mode, i)).collect();
        let ranked = self.ranker.rank_bonus(items, query, &bonus);
        ranked
            .into_iter()
            .take(MAX_ITEMS)
            .map(|r| {
                let item = items[r.index].clone();
                let mut row = row_of(&item);
                row.section = item.section.clone();
                Entry {
                    row,
                    target: Target::Item {
                        mode,
                        item: Box::new(item),
                    },
                }
            })
            .collect()
    }

    fn rebuild(&mut self) {
        self.entries.clear();
        if let Some(p) = &self.prompt {
            let step = &p.steps[p.step];
            if step.kind == StepKind::Choice {
                let words = filter_words(
                    step.choices.iter().map(|c| (c.title.as_str(), "")),
                    &self.text,
                );
                let rows: Vec<Entry> = words
                    .into_iter()
                    .map(|i| Entry {
                        row: plain_row(step.choices[i].title.clone(), None),
                        target: Target::Choice(step.choices[i].id.clone()),
                    })
                    .collect();
                self.entries = rows;
            }
        } else {
            // Taken out for the borrow, never cloned (a slot holds up to 500 items).
            let level = std::mem::replace(&mut self.level, Level::Main);
            match &level {
                Level::Main => self.rebuild_main(),
                Level::Help => self.rebuild_help(),
                Level::Mode(l) => self.rebuild_mode(l),
            }
            self.level = level;
        }
        let n = self.entries.len();
        if self.selected >= n {
            self.selected = n.saturating_sub(1);
        }
        self.offset = window::scroll(self.offset, self.selected, n, ROWS);
        self.highlight_window();
    }

    /// Highlights for the visible window only (masked prompts never get any).
    fn highlight_window(&mut self) {
        let n = self.entries.len();
        let masked = self
            .prompt
            .as_ref()
            .is_some_and(|p| p.steps[p.step].kind == StepKind::Masked);
        let q = self.text.trim().to_string();
        let end = (self.offset + ROWS).min(n);
        if !masked && !q.is_empty() {
            for e in &mut self.entries[self.offset..end] {
                if matches!(e.target, Target::Item { .. }) {
                    e.row.matched = self.ranker.highlight(&e.row.title, &q);
                }
            }
        }
        self.b_selection_changed();
    }

    fn rebuild_main(&mut self) {
        let typed = self.text.trim().to_string();
        let mut root = Vec::new();
        if typed.is_empty() {
            self.a_root_empty(&mut root);
        }
        self.push_section("", root);
        let q = typed.to_lowercase();
        let has = |s: &str| s.to_lowercase().contains(&q);
        // Recent (global)
        let recent: Vec<Entry> = self
            .recents
            .global
            .iter()
            .enumerate()
            .filter(|(_, r)| has(&r.title) || r.subtitle.as_deref().is_some_and(has))
            .map(|(i, r)| Entry {
                row: Row {
                    hint: r.url.as_ref().map(|_| "↵ open".to_string()),
                    ..plain_row(r.title.clone(), r.subtitle.clone())
                },
                target: Target::Recent(i, recent_ident(r)),
            })
            .collect();
        self.push_section("Recent", recent);
        if !typed.is_empty() {
            let mut root = Vec::new();
            self.a_root_rows(&typed, &mut root);
            self.push_section("", root);
        }
        let order: Vec<usize> = {
            let mut first: Vec<usize> = Vec::new();
            for (i, m) in self.modes.iter().enumerate() {
                let id = &m.meta().id;
                if m.meta().main && id != CONVERT && id != SEARCH {
                    first.push(i);
                }
            }
            first
        };
        for i in order {
            self.push_main_slot(i);
        }
        // Actions
        let acts: Vec<Entry> = self
            .actions
            .iter()
            .enumerate()
            .filter(|(_, a)| q.is_empty() || has(&a.title))
            .map(|(i, a)| Entry {
                row: plain_row(a.title.clone(), a.subtitle.clone()),
                target: Target::Action(i, format!("{}\0{}", a.mode, a.id)),
            })
            .collect();
        self.push_section("Actions", acts);
        let fallback = self.a_fallback(&typed);
        for id in [CONVERT, SEARCH] {
            if id == SEARCH && fallback.is_some() {
                continue;
            }
            if let Some(i) = self.mode_index(id)
                && self.modes[i].meta().main
            {
                self.push_main_slot(i);
            }
        }
        // Offers: what is typed, to each mode that submits.
        if let Some(rows) = fallback {
            self.push_section("", rows);
        } else if !typed.is_empty() {
            let offers: Vec<Entry> = self
                .modes
                .iter()
                .map(|m| m.meta())
                .filter(|m| m.submit && !m.prefix.is_empty())
                .map(|m| Entry {
                    row: Row {
                        section: Some(m.title.clone()),
                        ..plain_row(
                            format!("{} “{typed}”", m.title),
                            Some(format!("or type {MODE_MARK}{} first", m.prefix)),
                        )
                    },
                    target: Target::Enter {
                        prefix: m.prefix.clone(),
                        text: typed.clone(),
                    },
                })
                .collect();
            self.push_section("", offers);
        }
        // Waiting prefix hint (REF hint: "space enters >l …").
        let prefixes = self.prefixes();
        let refs: Vec<&str> = prefixes.iter().map(String::as_str).collect();
        if let Some(p) = prefix::waiting(&self.text, &refs) {
            let title = self
                .tools
                .iter()
                .find(|t| t.prefix == p)
                .map(|t| t.title.clone())
                .or_else(|| {
                    self.modes
                        .iter()
                        .find(|m| m.meta().prefix == p)
                        .map(|m| m.meta().title.clone())
                })
                .unwrap_or_default();
            self.note = Some(format!("space enters {MODE_MARK}{p} {title}"));
        } else if self
            .note
            .as_deref()
            .is_some_and(|n| n.starts_with("space enters"))
        {
            self.note = None;
        }
    }

    fn push_main_slot(&mut self, i: usize) {
        let Some(slot) = self.main_slots.get(&i).cloned() else {
            return;
        };
        let title = self.modes[i].meta().title.clone();
        if let Some(err) = &slot.error {
            let e = Entry {
                row: Row {
                    tone: Some(Tone::Bad),
                    ..plain_row(err.clone(), Some(title.clone()))
                },
                target: Target::Note,
            };
            self.push_section(&title, vec![e]);
            return;
        }
        let q = self.text.trim().to_string();
        let rows = self.item_entries(i, &slot.items, &q);
        self.push_section(&title, rows);
    }

    fn rebuild_help(&mut self) {
        let mut items: Vec<(Item, Target)> = Vec::new();
        for m in self.modes.iter().map(|m| m.meta()) {
            if m.prefix.is_empty() {
                continue;
            }
            items.push((
                Item {
                    section: Some(help::SECTION_PREFIXES.into()),
                    subtitle: Some(m.placeholder.clone()),
                    ..Item::new(
                        format!("help:mode:{}", m.prefix),
                        format!("{MODE_MARK}{}  {}", m.prefix, m.title),
                    )
                },
                Target::Enter {
                    prefix: m.prefix.clone(),
                    text: String::new(),
                },
            ));
        }
        for t in &self.tools {
            items.push((
                Item {
                    section: Some(help::SECTION_PREFIXES.into()),
                    subtitle: Some(t.description.clone()),
                    ..Item::new(
                        format!("help:mode:{}", t.prefix),
                        format!("{MODE_MARK}{}  {}", t.prefix, t.title),
                    )
                },
                Target::Enter {
                    prefix: t.prefix.clone(),
                    text: String::new(),
                },
            ));
        }
        let engines: Vec<&str> = self.engines.iter().map(String::as_str).collect();
        for (i, (title, sub)) in help::topics(&engines).into_iter().enumerate() {
            items.push((
                Item {
                    section: Some(help::SECTION_TOPICS.into()),
                    subtitle: Some(sub),
                    ..Item::new(format!("help:topic:{i}"), title)
                },
                Target::Note,
            ));
        }
        for (i, a) in self.actions.iter().enumerate() {
            items.push((
                Item {
                    section: Some(help::SECTION_ACTIONS.into()),
                    subtitle: a.subtitle.clone(),
                    ..Item::new(format!("help:action:{}", a.id), a.title.clone())
                },
                Target::Action(i, format!("{}\0{}", a.mode, a.id)),
            ));
        }
        // The help keeps its sections in order rather than ranking across them.
        let text = self.text.clone();
        let rows: Vec<Entry> = items
            .into_iter()
            .filter(|(it, _)| {
                !filter_words(
                    std::iter::once((it.title.as_str(), it.subtitle.as_deref().unwrap_or(""))),
                    &text,
                )
                .is_empty()
            })
            .map(|(it, target)| Entry {
                row: Row {
                    section: it.section.clone(),
                    ..plain_row(it.title, it.subtitle)
                },
                target,
            })
            .collect();
        self.push_section("", rows);
    }

    fn rebuild_mode(&mut self, l: &ModeLevel) {
        let meta = self.modes[l.mode].meta().clone();
        let label = l
            .parents
            .last()
            .map(|p| p.1.clone())
            .or_else(|| l.choices.clone())
            .or_else(|| l.tool.as_ref().map(|t| t.title.clone()))
            .unwrap_or_else(|| meta.title.clone());
        if let Some(err) = &l.slot.error {
            let e = Entry {
                row: Row {
                    tone: Some(Tone::Bad),
                    ..plain_row(err.clone(), None)
                },
                target: Target::Note,
            };
            self.push_section(&label, vec![e]);
            return;
        }
        let q = self.text.trim().to_string();
        let local = l.choices.is_some() || !l.parents.is_empty();
        // Submit modes and plugin answers are for exactly what is typed: ranked (score rule),
        // a child list / choices filtered locally.
        let mut rows = self.item_entries(l.mode, &l.slot.items, &q);
        // Parity G2: an empty link tool lists the links it opened before, ready to open.
        if let Some(t) = l.tool.as_ref().filter(|_| q.is_empty()) {
            let recent: Vec<Entry> = self
                .recents
                .tool(&t.prefix)
                .iter()
                .map(|r| {
                    let item = Item {
                        subtitle: r.subtitle.clone(),
                        url: r.url.clone(),
                        ..Item::new(r.item.clone().unwrap_or_default(), r.title.clone())
                    };
                    Entry {
                        row: row_of(&item),
                        target: Target::Item {
                            mode: l.mode,
                            item: Box::new(item),
                        },
                    }
                })
                .collect();
            if !recent.is_empty() {
                self.push_section("Recent", recent);
                if let Some(first) = rows.first_mut()
                    && first.row.section.is_none()
                {
                    first.row.section = Some(label.clone());
                }
            }
        }
        if !local && meta.submit {
            // A submitted answer is already for what is typed; filtering would hide it (REF).
            rows = l
                .slot
                .items
                .iter()
                .map(|item| Entry {
                    row: Row {
                        section: item.section.clone(),
                        ..row_of(item)
                    },
                    target: Target::Item {
                        mode: l.mode,
                        item: Box::new(item.clone()),
                    },
                })
                .collect();
        }
        // Recent ids first while nothing is typed (REF `withRecents`).
        if q.is_empty() && !local && meta.recents {
            let ids = self.recents.mode(&meta.id).to_vec();
            if !ids.is_empty() {
                let mut recent = Vec::new();
                for id in &ids {
                    if let Some(pos) = rows.iter().position(
                        |e| matches!(&e.target, Target::Item { item, .. } if &item.id == id),
                    ) {
                        let mut e = rows.remove(pos);
                        e.row.section = Some("Recent".into());
                        recent.push(e);
                    }
                }
                if !recent.is_empty() {
                    self.push_section("Recent", recent);
                    // the rest restart their own section label
                    if let Some(first) = rows.first_mut()
                        && first.row.section.is_none()
                    {
                        first.row.section = Some(label.clone());
                    }
                }
            }
        }
        let empty = rows.is_empty();
        self.push_section(&label, rows);
        let answered = !meta.submit || l.answered.is_some() || local;
        if empty && !answered && self.note.is_none() && !self.text.trim().is_empty() {
            // Parity G4 (REF hint `⏎ translate`): typed, not submitted yet.
            self.entries.push(Entry {
                row: Row {
                    note: true,
                    ..plain_row(format!("⏎ {}", meta.title), None)
                },
                target: Target::Note,
            });
        }
        if empty && l.slot.done && answered && self.note.is_none() {
            let t = l
                .slot
                .empty_text
                .clone()
                .unwrap_or_else(|| "No matches.".into());
            self.entries.push(Entry {
                row: Row {
                    note: true,
                    ..plain_row(t, None)
                },
                target: Target::Note,
            });
        }
    }

    // ----- model ----------------------------------------------------------------------------

    fn placeholder(&self) -> String {
        if let Some(p) = &self.prompt {
            let s = &p.steps[p.step];
            return s.placeholder.clone().unwrap_or_else(|| s.label.clone());
        }
        match &self.level {
            Level::Main => self
                .mode_index(SEARCH)
                .map(|i| self.modes[i].meta().placeholder.clone())
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| "Search or type > for a mode".into()),
            Level::Help => "Search the help".into(),
            Level::Mode(l) => {
                if let Some((_, t)) = l.parents.last() {
                    format!("Search {}…", ellipsis_free(t))
                } else if l.choices.is_some() {
                    "Choose".into()
                } else if let Some(t) = &l.tool {
                    format!("{} — ⏎ opens it", t.description)
                } else {
                    self.modes[l.mode].meta().placeholder.clone()
                }
            }
        }
    }

    fn crumb(&self) -> Option<String> {
        if let Some(p) = &self.prompt {
            let s = &p.steps[p.step];
            let mut c = format!(
                "{} · {} ({}/{})",
                ellipsis_free(&p.title),
                s.label,
                p.step + 1,
                p.steps.len()
            );
            let so_far: Vec<&str> = p
                .values
                .iter()
                .zip(&p.steps)
                .filter(|(v, s)| !v.is_empty() && s.kind != StepKind::Masked)
                .map(|(v, _)| v.as_str())
                .collect();
            if !so_far.is_empty() {
                c.push_str(" — ");
                c.push_str(&so_far.join("  ·  "));
            }
            return Some(c);
        }
        match &self.level {
            Level::Main => None,
            Level::Help => Some("Help".into()),
            Level::Mode(l) => {
                let title = l
                    .choices
                    .clone()
                    .or_else(|| l.tool.as_ref().map(|t| t.title.clone()))
                    .unwrap_or_else(|| self.modes[l.mode].meta().title.clone());
                Some(match l.parents.last() {
                    Some((_, p)) => format!("{title} › {p}"),
                    None => title,
                })
            }
        }
    }

    fn chip(&self) -> String {
        if self.prompt.is_some() {
            return String::new();
        }
        match &self.level {
            Level::Main => String::new(),
            Level::Help => HELP_PREFIX.to_string(),
            Level::Mode(l) if l.choices.is_some() => String::new(),
            Level::Mode(l) => match &l.tool {
                Some(t) => t.prefix.clone(),
                None => self.modes[l.mode].meta().prefix.clone(),
            },
        }
    }

    /// The frame to draw.
    pub fn model(&self) -> UiModel {
        let view = if let Some(d) = &self.detail {
            View::Detail(d.clone())
        } else if let Some(p) = &self.prompt {
            let s = &p.steps[p.step];
            View::Prompt(PromptView {
                title: p.title.clone(),
                label: s.label.clone(),
                kind: s.kind,
                step: p.step,
                steps: p.steps.len(),
                choices: s.choices.clone(),
                error: p.error.clone(),
            })
        } else {
            View::List
        };
        let masked = self
            .prompt
            .as_ref()
            .is_some_and(|p| p.steps[p.step].kind == StepKind::Masked);
        let end = (self.offset + ROWS).min(self.entries.len());
        let rows: Vec<Row> = self.entries[self.offset..end]
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let mut r = e.row.clone();
                if i == 0 && r.section.is_none() {
                    // first visible row names its section even when scrolled
                    r.section = self.entries[..self.offset + 1]
                        .iter()
                        .rev()
                        .find_map(|x| x.row.section.clone());
                }
                r
            })
            .collect();
        let selected = (!rows.is_empty()).then(|| self.selected - self.offset);
        // REF "Loading <mode>…": the mode's query is in flight (or waiting for its debounce).
        let loading = match &self.level {
            Level::Mode(l) if self.prompt.is_none() && self.detail.is_none() => {
                (!l.slot.done && self.reqs.contains_key(&l.slot.id))
                    || self.due.iter().any(|d| !d.main)
            }
            _ => false,
        };
        let note = match (&self.note, loading) {
            (Some(n), _) => Some(n.clone()),
            (None, true) => Some("Loading…".to_string()),
            (None, false) => None,
        };
        let crumb = self.crumb();
        let status = match (&note, &crumb) {
            (Some(n), Some(c)) => Some(format!("{c} · {n}")),
            (Some(n), None) => Some(n.clone()),
            (None, c) => c.clone(),
        };
        UiModel {
            view,
            input: Input {
                text: self.text.clone(),
                cursor: self.cursor,
                placeholder: self.placeholder(),
                masked,
                prefix: self.chip(),
                multiline: self.multiline(),
            },
            rows,
            selected,
            status,
            toast: self.toast.clone(),
            first: self.offset,
            total: self.entries.len(),
            panel: self.panel().cloned(),
            preview: self.preview().cloned().filter(|_| self.split()),
            split: self.split(),
            crumb,
        }
    }

    /// Every listed row (not windowed), for `magic palette query`.
    pub fn all_rows(&self) -> Vec<Row> {
        self.entries.iter().map(|e| e.row.clone()).collect()
    }

    /// Detail text is plain or md; exposed for the CLI.
    pub fn detail(&self) -> Option<(&str, &str, DetailFormat)> {
        self.detail
            .as_ref()
            .map(|d| (d.title.as_str(), d.text.as_str(), d.format))
    }
}

// Plan palette-7 seams: lane A and lane B hooks (children, so they see the private state).
#[path = "seam_a.rs"]
mod seam_a;
#[path = "seam_b.rs"]
mod seam_b;

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
