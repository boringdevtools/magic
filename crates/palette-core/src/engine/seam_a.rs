//! Lane A hooks (docs/plans/palette-7-plan.md section 5): frecency, root search, aliases,
//! fallbacks, confirm, pins. `state.rs` calls them (call sites frozen by lane 0); the pure parts
//! live in `frecency`, `root`, `alias`, `fallback`, `pins` and `rank`.
//!
//! A child module of `state` (declared there with `#[path]`), so it sees the engine's private
//! fields and `Entry` / `Target`.
//!
//! Synthetic rows (root mode / action / tool rows, fallback offers of prefix-less modes) are
//! `Target::Item`s whose id starts with [`root::MARK`]; [`Engine::a_confirm`] runs them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use super::{Engine, Entry, PromptState, SEARCH, TOOLS, Target, row_of};
use crate::engine::alias::{self, Problem};
use crate::engine::fallback::{self, Entry as Fb};
use crate::engine::frecency::{self, Pin, Usage};
use crate::engine::idmap::canonical;
use crate::engine::keys::Command;
use crate::engine::pins;
use crate::engine::prefix::MODE_MARK;
use crate::engine::rank::{BONUS_MAX, bonus};
use crate::engine::recents::Recent;
use crate::engine::root::{self, Cand, MARK};
use crate::model::{PaletteKey, Row, Toast};
use crate::modes::ActionReq;
use crate::proto::{Item, PromptStep, StepKind, Tone};
use crate::settings::Settings;

/// Usage key mode of root rows (mode / action / tool rows).
const ROOT: &str = "root";
/// Section of the root rows and of the pins.
const COMMANDS: &str = "Commands";
const PINNED: &str = "Pinned";
/// `PromptState.action` of the host's own confirm step.
const CONFIRM: &str = "\u{1f}confirm";
/// The word that confirms.
const YES: &str = "y";

/// A confirm step waiting for its answer.
#[derive(Debug, Clone)]
struct Pending {
    mode: usize,
    item: Item,
    action: String,
}

/// Lane A engine state.
#[derive(Debug, Default)]
pub(super) struct AState {
    usage: Usage,
    usage_path: Option<PathBuf>,
    dirty: bool,
    /// Usage file writes (tests).
    writes: u32,
    /// Fixed day (tests).
    day: Option<u32>,
    /// What `configure` got, re-applied when modes change.
    alias: BTreeMap<String, String>,
    prefix: BTreeMap<String, String>,
    order: Option<Vec<String>>,
    plan: alias::Plan,
    /// Each mode's own prefix (before any override).
    own: HashMap<String, String>,
    fallback: Option<Vec<Fb>>,
    frecency: HashSet<String>,
    pending: Option<Pending>,
    /// Skip the next `a_confirm` (the confirmed choice is replayed).
    confirmed: bool,
    /// Global actions held back while the root rows rank them (restored in `a_fallback`).
    stash: Option<Vec<super::GlobalAction>>,
}

/// Replaces the typed text before prefix parsing at the root (alias expansion, `=`). The cursor
/// goes to the end of `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rewrite {
    pub text: String,
}

fn synth(kind: &str, arg: &str, title: &str, subtitle: Option<String>) -> Item {
    Item {
        subtitle,
        ..Item::new(format!("{MARK}{kind}{MARK}{arg}"), title)
    }
}

fn split_synth(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix(MARK)?.split_once(MARK)
}

impl Engine {
    // ----- public API (daemon, lane B) -------------------------------------------------------

    /// Where usage (frecency, pins) is kept; loads it. `None` = memory only (tests, `query`).
    pub fn set_usage_file(&mut self, path: Option<PathBuf>) {
        self.a.usage = path.as_deref().map(Usage::load).unwrap_or_default();
        self.a.usage_path = path;
        self.a.dirty = false;
    }

    /// Apply `[alias]`, `[prefix]` and `[fallback]` to the modes registered now. Call again after
    /// plugin modes are added (`plugins_loaded = true` also checks plugin ids). Problem lines in
    /// file order; `Problem::plugin` = about a plugin mode.
    pub fn configure(&mut self, s: &Settings, plugins_loaded: bool) -> Vec<Problem> {
        self.a.alias = s.alias.clone();
        self.a.prefix = s.prefix.clone();
        self.a.order = s.fallback.order.clone();
        self.apply_config(plugins_loaded)
    }

    fn apply_config(&mut self, plugins_loaded: bool) -> Vec<Problem> {
        let metas: Vec<(String, String)> = self
            .modes
            .iter()
            .map(|m| {
                let id = m.meta().id.clone();
                let own = self
                    .a
                    .own
                    .entry(id.clone())
                    .or_insert_with(|| m.meta().prefix.clone())
                    .clone();
                (id, own)
            })
            .collect();
        let (plan, mut problems) =
            alias::plan(&metas, &self.a.alias, &self.a.prefix, plugins_loaded);
        let modes = std::mem::take(&mut self.modes);
        self.modes = modes
            .into_iter()
            .zip(&metas)
            .map(|(m, (id, own))| {
                let want = plan.prefixes.get(id).unwrap_or(own);
                if &m.meta().prefix == want {
                    m
                } else {
                    alias::Prefixed::wrap(m, want)
                }
            })
            .collect();
        self.a.plan = plan;
        self.a.fallback = self.a.order.clone().map(|o| {
            let ids: Vec<String> = metas.into_iter().map(|(id, _)| id).collect();
            let (entries, p) = fallback::parse(&o, &ids, plugins_loaded);
            problems.extend(p);
            entries
        });
        self.refilter_tools();
        self.rebuild();
        problems
    }

    /// Modes whose manifest sets `frecency = true` (rows with `score` may be reordered).
    pub fn set_frecency_modes(&mut self, ids: Vec<String>) {
        self.a.frecency = ids.into_iter().collect();
    }

    /// The usage store (frecency, pins).
    pub fn usage(&self) -> &frecency::Usage {
        &self.a.usage
    }

    /// "Reset ranking" ([`pins::RESET_RANKING`]): forget the scores, keep the pins.
    pub fn reset_ranking(&mut self) {
        self.a.usage.reset();
        self.a.dirty = true;
        self.rebuild();
    }

    /// Pin / unpin the selected item; `None` = the selected row is not an item.
    pub fn toggle_pin(&mut self) -> Option<bool> {
        let Some(Entry {
            target: Target::Item { mode, item },
            ..
        }) = self.entries.get(self.selected)
        else {
            return None;
        };
        if item.id.starts_with(MARK) {
            return None;
        }
        let pin = Pin {
            mode: canonical(&self.modes[*mode].meta().id).to_string(),
            item: item.id.clone(),
            title: item.title.clone(),
            url: item.url.clone(),
        };
        let on = self.a.usage.toggle_pin(pin);
        self.a.dirty = true;
        self.toast = Some(Toast {
            text: if on { "Pinned" } else { "Unpinned" }.into(),
            tone: Tone::Ok,
        });
        Some(on)
    }

    fn day(&self) -> u32 {
        self.a.day.unwrap_or_else(frecency::today)
    }

    fn bump(&mut self, mode: &str, item: &str) {
        let day = self.day();
        self.a
            .usage
            .bump(&frecency::key(canonical(mode), item), day);
        self.a.dirty = true;
    }

    fn score_of(&self, mode: &str, item: &str) -> f32 {
        if self.a.usage.items.is_empty() {
            return 0.0;
        }
        bonus(
            self.a
                .usage
                .decayed(&frecency::key(canonical(mode), item), self.day()),
        )
    }

    // ----- hooks ------------------------------------------------------------------------------

    /// A `Command::Shortcut` key no item action used (Alt+1..9, pin key). `Some(true)` = used.
    pub(super) fn a_key(&mut self, c: Command) -> Option<bool> {
        let Command::Shortcut(k) = c else { return None };
        if let Some(n) = pins::alt_digit(k) {
            return Some(self.click(n));
        }
        if Some(k) == pins::PIN_KEY.parse::<PaletteKey>().ok() && self.prompt.is_none() {
            return self.toggle_pin().map(|_| true);
        }
        None
    }

    /// Called on every text change at the root, before prefix parsing.
    pub(super) fn a_rewrite(&self, text: &str) -> Option<Rewrite> {
        if self.a.plan.rewrites.is_empty() || !text.starts_with(MODE_MARK) {
            return None;
        }
        alias::rewrite(text, &self.a.plan.rewrites, &self.prefixes()).map(|text| Rewrite { text })
    }

    /// Usage bonus of one item of mode `mode`, added inside its rank tier. Rows with plugin
    /// `score` get none unless the mode opted in (`frecency = true`); pins get the most.
    pub(super) fn a_bonus(&self, mode: usize, item: &Item) -> f32 {
        let u = &self.a.usage;
        if u.items.is_empty() && u.pins.is_empty() {
            return 0.0;
        }
        let id = &self.modes[mode].meta().id;
        if item.score.is_some() && !self.a.frecency.contains(id) {
            return 0.0;
        }
        if !u.pins.is_empty() && u.pinned(canonical(id), &item.id) {
            return BONUS_MAX;
        }
        self.score_of(id, &item.id)
    }

    /// Pins lead the root while nothing is typed.
    pub(super) fn a_root_empty(&mut self, rows: &mut Vec<Entry>) {
        for p in &self.a.usage.pins {
            let Some(mode) = self.mode_index(canonical(&p.mode)) else {
                continue;
            };
            let item = Item {
                url: p.url.clone(),
                ..Item::new(p.item.clone(), p.title.clone())
            };
            let mut row = row_of(&item);
            row.section = rows.is_empty().then(|| PINNED.to_string());
            rows.push(Entry {
                row,
                target: Target::Item {
                    mode,
                    item: Box::new(item),
                },
            });
        }
    }

    /// Root rows for a typed query: aliases first, then one ranking over modes, link tools and
    /// global actions (the Actions section below is held back meanwhile: no row twice).
    pub(super) fn a_root_rows(&mut self, query: &str, rows: &mut Vec<Entry>) {
        let q = query.to_lowercase();
        self.alias_rows(&q, query, rows);
        // candidates: (title, subtitle, target mode, synthetic kind, arg, usage item)
        let mut cands: Vec<(String, Option<String>, usize, &str, String)> = Vec::new();
        for (i, m) in self.modes.iter().enumerate() {
            let m = m.meta();
            if m.title.is_empty() || m.id == SEARCH || m.id == TOOLS {
                continue;
            }
            let sub = if m.prefix.is_empty() {
                None
            } else {
                Some(format!("{MODE_MARK}{}", m.prefix))
            };
            cands.push((m.title.clone(), sub, i, "mode", m.id.clone()));
        }
        if let Some(t) = self.mode_index(TOOLS) {
            for tool in &self.tools {
                cands.push((
                    tool.title.clone(),
                    Some(format!("{MODE_MARK}{}", tool.prefix)),
                    t,
                    "tool",
                    tool.prefix.clone(),
                ));
            }
        }
        for a in &self.actions {
            if let Some(i) = self.mode_index(&a.mode) {
                cands.push((
                    a.title.clone(),
                    a.subtitle.clone(),
                    i,
                    "action",
                    format!("{}\0{}", a.mode, a.id),
                ));
            }
        }
        let scored: Vec<f32> = cands
            .iter()
            .map(|c| self.score_of(ROOT, &format!("{}:{}", c.3, c.4)))
            .collect();
        let list: Vec<Cand> = cands
            .iter()
            .zip(&scored)
            .map(|(c, b)| Cand {
                title: &c.0,
                bonus: *b,
                max_tier: if c.3 == "action" {
                    root::SUBSTRING
                } else {
                    root::WORD
                },
            })
            .collect();
        let mut shown = 0;
        for (_, i) in root::rank(&mut self.ranker, &list, query) {
            if cands[i].3 != "action" {
                if shown == root::MAX {
                    continue;
                }
                shown += 1;
            }
            let (title, sub, mode, kind, arg) = cands[i].clone();
            let item = synth(kind, &arg, &title, sub);
            let mut row = row_of(&item);
            row.hint = Some(
                if kind == "action" {
                    "↵ run"
                } else {
                    "↵ open"
                }
                .into(),
            );
            rows.push(Entry {
                row,
                target: Target::Item {
                    mode,
                    item: Box::new(item),
                },
            });
        }
        if let Some(first) = rows.first_mut() {
            first.row.section = Some(COMMANDS.into());
        }
        self.a.stash = Some(std::mem::take(&mut self.actions));
    }

    /// Item and URL aliases matching what is typed.
    fn alias_rows(&self, q: &str, typed: &str, rows: &mut Vec<Entry>) {
        for (a, t) in &self.a.plan.items {
            match t {
                alias::Target::Item { mode, item } if q == a.as_str() => {
                    let Some(m) = self.mode_index(mode) else {
                        continue;
                    };
                    let found = self
                        .main_slots
                        .get(&m)
                        .and_then(|s| s.items.iter().find(|x| &x.id == item).cloned())
                        .unwrap_or_else(|| Item::new(item.clone(), item.clone()));
                    let mut row = row_of(&found);
                    row.badge = None;
                    row.subtitle = Some(format!("alias {a}"));
                    rows.push(Entry {
                        row,
                        target: Target::Item {
                            mode: m,
                            item: Box::new(found),
                        },
                    });
                }
                alias::Target::Url(url) => {
                    let rest = if q == a.as_str() {
                        ""
                    } else if let Some(r) = q.strip_prefix(a.as_str())
                        && r.starts_with(' ')
                    {
                        typed[a.len()..].trim()
                    } else {
                        continue;
                    };
                    let link = crate::link::build_link_url(url, &[], rest);
                    let mode = self.mode_index(SEARCH).unwrap_or(0);
                    if self.modes.is_empty() {
                        continue;
                    }
                    let item = Item {
                        url: Some(link.clone()),
                        subtitle: Some(link),
                        ..Item::new(format!("{MARK}url{MARK}{a}"), format!("{a} “{rest}”"))
                    };
                    rows.push(Entry {
                        row: row_of(&item),
                        target: Target::Item {
                            mode,
                            item: Box::new(item),
                        },
                    });
                }
                _ => {}
            }
        }
    }

    /// The fallback section in the user's `[fallback] order`. `None` = today's rows.
    pub(super) fn a_fallback(&mut self, query: &str) -> Option<Vec<Entry>> {
        if let Some(a) = self.a.stash.take() {
            self.actions = a;
        }
        let order = self.a.fallback.clone()?;
        if query.is_empty() {
            return None;
        }
        let mut rows = Vec::new();
        for e in order {
            match e {
                Fb::Search(engine) => {
                    let Some(i) = self.mode_index(SEARCH) else {
                        continue;
                    };
                    let items: Vec<Item> = self
                        .main_slots
                        .get(&i)
                        .map(|s| s.items.clone())
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|it| {
                            engine
                                .as_deref()
                                .is_none_or(|n| fallback::is_engine(&it.id, n))
                        })
                        .collect();
                    let title = self.modes[i].meta().title.clone();
                    let mut part = self.item_entries(i, &items, query);
                    if let Some(f) = part.first_mut() {
                        f.row.section = Some(title);
                    }
                    rows.extend(part);
                }
                Fb::Mode(id) => {
                    let Some(i) = self.mode_index(&id) else {
                        continue;
                    };
                    let m = self.modes[i].meta().clone();
                    let title = format!("{} “{query}”", m.title);
                    let (sub, target) = if m.prefix.is_empty() {
                        let item = synth("enter", &m.id, &title, None);
                        (
                            None,
                            Target::Item {
                                mode: i,
                                item: Box::new(item),
                            },
                        )
                    } else {
                        (
                            Some(format!("or type {MODE_MARK}{} first", m.prefix)),
                            Target::Enter {
                                prefix: m.prefix.clone(),
                                text: query.to_string(),
                            },
                        )
                    };
                    rows.push(Entry {
                        row: Row {
                            section: Some(m.title.clone()),
                            title,
                            subtitle: sub,
                            ..Row::default()
                        },
                        target,
                    });
                }
            }
        }
        Some(rows)
    }

    /// Before Enter on `item` runs `action`: synthetic rows run here; `confirm` opens the host's
    /// y/N step. `true` = handled, stop.
    pub(super) fn a_confirm(&mut self, mode: usize, item: &Item, action: &str) -> bool {
        if std::mem::take(&mut self.a.confirmed) {
            return false;
        }
        if let Some((kind, arg)) = split_synth(&item.id) {
            let (kind, arg) = (kind.to_string(), arg.to_string());
            return self.run_synth(mode, &kind, &arg);
        }
        let msg = if action == "default" {
            item.confirm.clone()
        } else {
            item.actions
                .iter()
                .find(|a| a.id == action)
                .and_then(|a| a.confirm.clone())
        };
        let Some(msg) = msg.filter(|m| !m.trim().is_empty()) else {
            return false;
        };
        let title = if action == "default" {
            item.title.clone()
        } else {
            item.actions
                .iter()
                .find(|a| a.id == action)
                .map(|a| a.title.clone())
                .unwrap_or_else(|| item.title.clone())
        };
        self.a.pending = Some(Pending {
            mode,
            item: item.clone(),
            action: action.to_string(),
        });
        self.prompt = Some(PromptState {
            mode,
            title,
            action: CONFIRM.into(),
            item: Some(item.id.clone()),
            steps: vec![PromptStep {
                name: "confirm".into(),
                label: msg,
                kind: StepKind::Confirm,
                placeholder: Some(format!("{YES} + Enter = yes, Esc = no")),
                value: None,
                choices: Vec::new(),
                word: Some(YES.into()),
            }],
            step: 0,
            values: Vec::new(),
            error: None,
        });
        self.set_text_quiet("");
        self.selected = 0;
        true
    }

    fn run_synth(&mut self, mode: usize, kind: &str, arg: &str) -> bool {
        match kind {
            "mode" => {
                self.bump(ROOT, &format!("mode:{arg}"));
                let prefix = self.modes[mode].meta().prefix.clone();
                if prefix.is_empty() {
                    self.enter_mode(mode, None, "");
                } else {
                    self.set_text(&format!("{MODE_MARK}{prefix} "));
                }
            }
            "tool" => {
                self.bump(ROOT, &format!("tool:{arg}"));
                self.set_text(&format!("{MODE_MARK}{arg} "));
            }
            "action" => {
                self.bump(ROOT, &format!("action:{arg}"));
                let a = self
                    .actions
                    .iter()
                    .find(|a| format!("{}\0{}", a.mode, a.id) == arg)
                    .cloned();
                if let Some(a) = a {
                    self.run_global(&a);
                }
            }
            "enter" => {
                let text = self.text.trim().to_string();
                self.enter_mode(mode, None, &text);
            }
            // url aliases are opened by the host (`url` set); nothing else is synthetic
            _ => return false,
        }
        true
    }

    /// `item` of `mode` was chosen (recorded unless `item.ephemeral`).
    pub(super) fn a_chosen(&mut self, mode: usize, item: &Item) {
        if item.ephemeral || item.id.starts_with(MARK) {
            return;
        }
        let id = self.modes[mode].meta().id.clone();
        self.bump(&id, &item.id);
    }

    /// The last step of a prompt was entered. `true` = it was the host's confirm step: the
    /// confirmed choice runs now.
    pub(super) fn a_prompt_done(&mut self, p: &PromptState) -> bool {
        if p.action != CONFIRM {
            return false;
        }
        self.set_text_quiet("");
        self.selected = 0;
        let Some(c) = self.a.pending.take() else {
            return true;
        };
        if c.mode >= self.modes.len() {
            return true;
        }
        if c.action == "default" {
            self.a.confirmed = true;
            self.choose_item(c.mode, c.item);
            self.a.confirmed = false;
        } else {
            let title = c
                .item
                .actions
                .iter()
                .find(|a| a.id == c.action)
                .map(|a| a.title.clone())
                .unwrap_or_else(|| c.item.title.clone());
            self.a_chosen(c.mode, &c.item);
            let req = ActionReq {
                id: 0,
                action: c.action,
                item: Some(c.item.id.clone()),
                inputs: BTreeMap::new(),
            };
            self.send_action(c.mode, title, req);
        }
        true
    }

    /// The text changed inside a prompt: a plain digit 1..9 in a choice step picks that choice.
    pub(super) fn a_prompt_text(&mut self) -> bool {
        let Some(p) = &self.prompt else { return false };
        let step = &p.steps[p.step];
        if step.kind != StepKind::Choice {
            return false;
        }
        let Some(n) = pins::plain_digit(&self.text, step.choices.len()) else {
            return false;
        };
        self.set_text_quiet("");
        self.rebuild();
        self.selected = n;
        self.prompt_enter();
        self.rebuild();
        true
    }

    /// Enter on a global Recent row: record usage. Never opens a confirm.
    pub(super) fn a_recent(&mut self, r: &Recent) -> bool {
        match &r.item {
            Some(item) => self.bump(&r.mode, item),
            None => self.bump(ROOT, &format!("action:{}\0{}", r.mode, r.action)),
        }
        false
    }

    /// The palette hides: write the usage file if it changed.
    pub(super) fn a_flush(&mut self) {
        if let Some(a) = self.a.stash.take() {
            self.actions = a;
        }
        if !self.a.dirty {
            return;
        }
        self.a.dirty = false;
        if let Some(p) = &self.a.usage_path {
            self.a.writes += 1;
            if let Err(e) = self.a.usage.save(p) {
                eprintln!("palette: {}: {e}", p.display());
            }
        }
    }
}

#[cfg(test)]
#[path = "seam_a_tests.rs"]
mod tests;
