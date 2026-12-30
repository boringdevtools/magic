//! Lane B hooks (docs/plans/palette-7-plan.md section 6): actions panel and split preview.
//! `state.rs` calls them; pure parts live in `panel.rs` and `preview.rs`.
//!
//! Panel: Ctrl+K toggles it on the selected row (list view only); while open it eats every key:
//! typing filters, Up/Down move, Enter runs, a row's own shortcut runs it, Esc closes the panel
//! only. Preview: only inside a mode (never the main search); the selection must rest
//! [`preview::SETTLE`] on an item with `preview:true`, then one request goes out; an answer whose
//! id or item is not the pending one is dropped; the old text stays (marked stale) until then.
//!
//! A child module of `state` (declared there with `#[path]`), so it sees the engine's private
//! fields.

use std::collections::BTreeMap;
use std::time::Instant;

use super::{Engine, Entry, Level, Out, Target};
use crate::engine::idmap::canonical;
use crate::engine::keys::Command;
use crate::engine::panel::{self, PanelRow, PanelView};
use crate::engine::preview::{self, PreviewView};
use crate::engine::root::MARK;
use crate::model::{PaletteKey, Toast};
use crate::modes::{ActionReq, Sink};
use crate::proto::{Effect, Item, PluginMsg, Tone};

#[derive(Debug)]
pub(super) struct PanelState {
    all: Vec<PanelRow>,
    /// The row the panel was opened on (mode index, item).
    target: Option<(usize, Item)>,
    view: PanelView,
}

/// Lane B engine state (panel, pending preview).
#[derive(Debug, Default)]
pub(super) struct BState {
    pub(super) panel: Option<PanelState>,
    /// Shown preview (possibly stale).
    view: Option<PreviewView>,
    /// The item the selection rests on (mode index, item id) and when to ask for it.
    want: Option<(usize, String)>,
    at: Option<Instant>,
    /// The request in flight: id and item.
    pending: Option<(u64, String)>,
    /// Requests sent (tests).
    pub(super) sent: u64,
}

fn same_key(a: &str, k: PaletteKey) -> bool {
    a.parse::<PaletteKey>().ok().map(|p| p.to_string()) == Some(k.to_string())
}

impl Engine {
    /// The open actions panel.
    pub fn panel(&self) -> Option<&PanelView> {
        self.b.panel.as_ref().map(|p| &p.view)
    }

    /// The detail pane's content (split preview), if any.
    pub fn preview(&self) -> Option<&PreviewView> {
        self.b.view.as_ref()
    }

    /// The list reserves the split column: inside a mode that declares `preview`, or whose
    /// listed items offer previews. Never in the main search.
    pub fn split(&self) -> bool {
        let Level::Mode(l) = &self.level else {
            return false;
        };
        if self.prompt.is_some() || self.detail.is_some() {
            return false;
        }
        self.modes[l.mode].meta().preview
            || self
                .entries
                .iter()
                .any(|e| matches!(&e.target, Target::Item { item, .. } if item.preview))
    }

    /// Pointer: run panel row `i` (index into [`PanelView::rows`]).
    pub fn panel_click(&mut self, i: usize) -> bool {
        let Some(p) = &mut self.b.panel else {
            return false;
        };
        if i >= p.view.rows.len() {
            return false;
        }
        p.view.selected = i;
        self.panel_run();
        self.rebuild();
        true
    }

    fn selected_item(&self) -> Option<(usize, Item)> {
        match self.entries.get(self.selected) {
            Some(Entry {
                target: Target::Item { mode, item },
                ..
            }) => Some((*mode, (**item).clone())),
            _ => None,
        }
    }

    fn panel_open(&mut self) {
        let target = self.selected_item();
        let pinned = target.as_ref().and_then(|(m, it)| {
            (!it.id.starts_with(MARK)).then(|| {
                let mode = canonical(&self.modes[*m].meta().id).to_string();
                self.usage().pinned(&mode, &it.id)
            })
        });
        let root = matches!(self.level, Level::Main);
        let all = panel::rows(target.as_ref().map(|(_, it)| it), pinned, root);
        if all.is_empty() {
            self.toast = Some(Toast {
                text: "No actions".into(),
                tone: Tone::Info,
            });
            return;
        }
        let title = target
            .as_ref()
            .map(|(_, it)| it.title.clone())
            .unwrap_or_else(|| "Actions".into());
        self.toast = None;
        self.b.panel = Some(PanelState {
            view: PanelView {
                title,
                rows: all.clone(),
                selected: 0,
                filter: String::new(),
            },
            all,
            target,
        });
    }

    /// Close the panel when what it was opened on is gone: a late answer opened a prompt, a
    /// detail or another list, or the selected row is no longer its item.
    fn panel_check(&mut self) {
        let Some(p) = &self.b.panel else {
            return;
        };
        let gone = self.prompt.is_some()
            || self.detail.is_some()
            || match &p.target {
                Some((mode, item)) => self
                    .selected_item()
                    .is_none_or(|(m, it)| m != *mode || it.id != item.id),
                None => !matches!(self.level, Level::Main),
            };
        if gone {
            self.b.panel = None;
        }
    }

    fn panel_refilter(&mut self) {
        if let Some(p) = &mut self.b.panel {
            p.view.rows = panel::filter(&p.all, &p.view.filter);
            p.view.selected = 0;
        }
    }

    /// Run the selected panel row and close the panel.
    fn panel_run(&mut self) {
        let Some(p) = self.b.panel.take() else {
            return;
        };
        let Some(row) = p.view.rows.get(p.view.selected).cloned() else {
            self.b.panel = Some(p);
            return;
        };
        if row.id == panel::RESET_RANKING {
            self.reset_ranking();
            self.toast = Some(Toast {
                text: "Ranking reset".into(),
                tone: Tone::Ok,
            });
            return;
        }
        let Some((mode, item)) = p.target else {
            return;
        };
        let mode_id = self.modes[mode].meta().id.clone();
        let effect = match row.id.as_str() {
            panel::PIN => {
                if let Some(i) = self.entries.iter().position(|e| {
                    matches!(&e.target, Target::Item { mode: m, item: it }
                        if *m == mode && it.id == item.id)
                }) {
                    self.selected = i;
                    self.toggle_pin();
                }
                return;
            }
            panel::COPY => item.copy.clone().map(|text| Effect::Copy {
                text,
                keep: false,
                secret: false,
            }),
            panel::OPEN_URL => item.url.clone().map(|url| Effect::OpenUrl { url }),
            panel::COPY_URL => item.url.clone().map(|text| Effect::Copy {
                text,
                keep: false,
                secret: false,
            }),
            _ => None,
        };
        if row.host {
            if let Some(effect) = effect {
                self.a_chosen(mode, &item);
                self.out.push(Out::Effect {
                    mode: mode_id,
                    rid: None,
                    effect,
                });
                self.out.push(Out::Hide);
                self.hide();
            }
            return;
        }
        let a = ActionReq {
            id: 0,
            action: row.id.clone(),
            item: Some(item.id.clone()),
            inputs: BTreeMap::new(),
        };
        if self.a_confirm(mode, &item, &a.action) {
            return;
        }
        self.a_chosen(mode, &item);
        self.send_action(mode, row.title, a);
    }

    /// Typed text while the panel is open goes to its filter. `true` = used.
    pub(super) fn b_insert(&mut self, s: &str) -> bool {
        self.panel_check();
        let Some(p) = &mut self.b.panel else {
            return false;
        };
        p.view.filter.push_str(s);
        self.panel_refilter();
        true
    }

    /// First look at every key (the open panel eats keys). `Some(used)` ends the key.
    pub(super) fn b_key(&mut self, c: Command) -> Option<bool> {
        let toggle = matches!(c, Command::Shortcut(k) if same_key(panel::PANEL_KEY, k));
        self.panel_check();
        let Some(p) = &mut self.b.panel else {
            if toggle && self.prompt.is_none() && self.detail.is_none() {
                self.panel_open();
                return Some(true);
            }
            return None;
        };
        let n = p.view.rows.len();
        match c {
            _ if toggle => self.b.panel = None,
            Command::Back => self.b.panel = None,
            Command::Move(d) | Command::Page(d) if n > 0 => {
                p.view.selected = super::window::step(p.view.selected, d, n);
            }
            Command::Enter => self.panel_run(),
            Command::Backspace => {
                p.view.filter.pop();
                self.panel_refilter();
            }
            Command::BackspaceWord => {
                p.view.filter.clear();
                self.panel_refilter();
            }
            Command::NewLine(k) | Command::Shortcut(k) => {
                if let Some(i) = p
                    .view
                    .rows
                    .iter()
                    .position(|r| r.key.as_deref().is_some_and(|s| same_key(s, k)))
                {
                    p.view.selected = i;
                    self.panel_run();
                }
            }
            _ => {}
        }
        Some(true)
    }

    /// The palette hides: close the panel, drop the pending preview.
    pub(super) fn b_reset(&mut self) {
        self.b.panel = None;
        self.b.view = None;
        self.b.want = None;
        self.b.at = None;
        self.b.pending = None;
    }

    /// After every rebuild of the visible window (selection may have moved).
    pub(super) fn b_selection_changed(&mut self) {
        if !self.open {
            return;
        }
        self.panel_check();
        let cur = match (&self.level, self.entries.get(self.selected)) {
            (
                Level::Mode(_),
                Some(Entry {
                    target: Target::Item { mode, item },
                    ..
                }),
            ) if item.preview && self.prompt.is_none() && self.detail.is_none() => {
                Some((*mode, item.id.clone()))
            }
            _ => None,
        };
        if cur == self.b.want {
            return;
        }
        self.b.pending = None;
        match cur {
            None => {
                self.b.want = None;
                self.b.at = None;
                self.b.view = None;
            }
            Some(k) => {
                if let Some(v) = &mut self.b.view {
                    v.stale = v.item != k.1;
                }
                self.b.at = Some(Instant::now() + preview::SETTLE);
                self.b.want = Some(k);
            }
        }
    }

    /// A `preview` answer (`msg` is `PluginMsg::Preview` with this `id`).
    pub(super) fn b_preview_answer(&mut self, id: u64, msg: PluginMsg) {
        let PluginMsg::Preview {
            item,
            title,
            format,
            text,
            kv,
            ..
        } = msg
        else {
            return;
        };
        if self.b.pending.as_ref() != Some(&(id, item.clone())) {
            return; // superseded or unknown
        }
        self.b.pending = None;
        self.b.view = Some(PreviewView {
            item,
            title,
            format,
            text: preview::cut(text),
            kv,
            stale: false,
        });
    }

    /// A terminal non-preview answer (`done`, `error`) to the pending preview: no preview for
    /// that item, so drop the stale text. `true` = it was the preview's id.
    pub(super) fn b_preview_failed(&mut self, id: u64) -> bool {
        if self.b.pending.as_ref().is_none_or(|(p, _)| *p != id) {
            return false;
        }
        self.b.pending = None;
        self.b.view = None;
        true
    }

    /// When lane B next needs `b_poll` (preview settle timer); never while hidden.
    pub(super) fn b_deadline(&self) -> Option<Instant> {
        self.b.at.filter(|_| self.open)
    }

    /// Called from `poll_at` before the answers are pumped.
    pub(super) fn b_poll(&mut self, now: Instant) {
        let Some(at) = self.b.at else {
            return;
        };
        if at > now || !self.open {
            return;
        }
        self.b.at = None;
        let Some((mode, item)) = self.b.want.clone() else {
            return;
        };
        self.next_id += 1;
        let id = self.next_id;
        self.b.pending = Some((id, item.clone()));
        self.b.sent += 1;
        let sink = Sink::new(id, self.modes[mode].meta().id.clone(), self.sink_tx.clone());
        self.modes[mode].preview(&item, sink);
    }
}

#[cfg(test)]
#[path = "seam_b_tests.rs"]
mod tests;
