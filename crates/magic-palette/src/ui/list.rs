//! Blitz view: list (50 pooled rows + visible window).
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md).

use blitz_dom::NodeId;
use cascivo_blitz::Dom;
use palette_core::model::{MAX_ROWS, Row};

use super::ellipsis::Fit;
use super::rows::{RowNodes, section_count, window};
use super::theme::Metrics;

pub struct ListNodes {
    pub root: NodeId,
    pool: Vec<RowNodes>,
    first: usize,
    shown: usize,
    metrics: Metrics,
    /// Height the input's extra lines take from the list.
    pub less: f32,
}

impl ListNodes {
    pub fn lookup(dom: &Dom, metrics: Metrics) -> Option<Self> {
        let root = dom.query("#v-list")?;
        let ids = dom.query_all_in(root, ".row");
        let pool: Vec<RowNodes> = ids
            .into_iter()
            .filter_map(|n| RowNodes::lookup(dom, n))
            .collect();
        (pool.len() == MAX_ROWS).then_some(Self {
            root,
            pool,
            first: 0,
            shown: 0,
            metrics,
            less: 0.0,
        })
    }

    /// Index range of `rows` currently shown.
    pub fn visible(&self) -> (usize, usize) {
        (self.first, self.first + self.shown)
    }

    /// Index into the model's rows of the shown row holding `node` (a hit-test result).
    pub fn row_of(&self, doc: &blitz_dom::BaseDocument, node: NodeId) -> Option<usize> {
        let mut n = Some(node);
        while let Some(id) = n {
            if let Some(slot) = self.pool.iter().position(|r| r.root == id) {
                return (slot < self.shown).then_some(self.first + slot);
            }
            if id == self.root {
                return None;
            }
            n = doc.get_node(id)?.parent;
        }
        None
    }

    /// `prefix`: the mode chip (icon tile fallback); `complete`: `rows` holds every item
    /// (section counts of the last section).
    pub fn set(
        &mut self,
        dom: &mut Dom,
        rows: &[Row],
        selected: Option<usize>,
        prefix: &str,
        complete: bool,
        mut fit: Option<&mut Fit>,
    ) {
        let complete = complete && rows.len() <= MAX_ROWS;
        let rows = &rows[..rows.len().min(MAX_ROWS)];
        let metrics = Metrics {
            list_h: self.metrics.list_h - self.less,
            ..self.metrics
        };
        let (first, last) = window(rows, selected, self.first, &metrics);
        // The section the first shown row is in (the engine names it on the first model row).
        let mut section = rows[..first.min(rows.len())]
            .iter()
            .rev()
            .find_map(|r| r.section.as_deref());
        // Pool slot i shows rows[first + i]; slots past the window are hidden.
        for (i, slot) in self.pool.iter_mut().enumerate() {
            let idx = first + i;
            if idx < last {
                let r = &rows[idx];
                section = r.section.as_deref().or(section);
                slot.set(
                    dom,
                    r,
                    selected == Some(idx),
                    prefix,
                    section,
                    section_count(rows, idx, complete),
                    fit.as_deref_mut(),
                );
            } else if i < self.shown.max(last - first) {
                slot.hide(dom);
            }
        }
        self.first = first;
        self.shown = last - first;
    }

    /// The row rect node (`.main`) of model row `idx` when shown (hover).
    pub fn main_of(&self, idx: usize) -> Option<NodeId> {
        let slot = idx.checked_sub(self.first)?;
        (slot < self.shown).then(|| self.pool[slot].main)
    }

    /// Hide every shown row (empty state, skeleton).
    pub fn clear(&mut self, dom: &mut Dom) {
        for slot in self.pool.iter_mut().take(self.shown) {
            slot.hide(dom);
        }
        self.first = 0;
        self.shown = 0;
    }
}
