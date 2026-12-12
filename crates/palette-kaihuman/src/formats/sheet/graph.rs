//! Dependency graph (port of `sheet/graph.ts`), keyed by `row * 16384 + col` (`addr::cell_key`).
//! A range is one entry per column it spans (with its row interval), not one edge per covered
//! cell, so `SUM(A:A)` stays cheap.

use super::addr::{MAX_COLS, RangeRef, cell_key};
use super::parse::FormulaRef;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct RangeEntry {
    r0: usize,
    r1: usize,
    dependent: usize,
}

/// Insertion-ordered set (JS `Set` iteration order) with O(1) removal via tombstones.
#[derive(Debug)]
struct OrderedSet<T: Copy + Eq + Hash> {
    items: Vec<Option<T>>,
    index: HashMap<T, usize>,
}

impl<T: Copy + Eq + Hash> OrderedSet<T> {
    fn new() -> Self {
        Self {
            items: Vec::new(),
            index: HashMap::new(),
        }
    }

    fn insert(&mut self, v: T) {
        if !self.index.contains_key(&v) {
            self.index.insert(v, self.items.len());
            self.items.push(Some(v));
        }
    }

    fn remove(&mut self, v: &T) {
        if let Some(i) = self.index.remove(v) {
            self.items[i] = None;
            if self.items.len() > 32 && self.index.len() * 2 < self.items.len() {
                self.items.retain(Option::is_some);
                for (i, it) in self.items.iter().enumerate() {
                    if let Some(t) = it {
                        self.index.insert(*t, i);
                    }
                }
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    fn iter(&self) -> impl Iterator<Item = &T> {
        self.items.iter().flatten()
    }
}

#[derive(Debug, Default)]
struct Owned {
    points: Vec<usize>,
    ranges: Vec<(usize, RangeEntry)>,
}

#[derive(Debug, Default)]
pub struct DepGraph {
    /// precedent cell -> dependents
    points: HashMap<usize, OrderedSet<usize>>,
    /// column -> range entries covering it
    columns: HashMap<usize, OrderedSet<RangeEntry>>,
    /// dependent -> what it registered, for removal
    owned: HashMap<usize, Owned>,
    cycle_set: HashSet<usize>,
}

impl<T: Copy + Eq + Hash> Default for OrderedSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl DepGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the precedents of `cell`.
    pub fn set_deps(&mut self, cell: usize, refs: &[FormulaRef]) {
        self.clear(cell);
        if refs.is_empty() {
            return;
        }
        let mut mine = Owned::default();
        for r in refs {
            match r {
                FormulaRef::Range(RangeRef { from, to, .. }) => {
                    let entry = RangeEntry {
                        r0: from.row,
                        r1: to.row,
                        dependent: cell,
                    };
                    for c in from.col..=to.col {
                        self.columns.entry(c).or_default().insert(entry);
                        mine.ranges.push((c, entry));
                    }
                }
                FormulaRef::Cell(a) => {
                    let k = cell_key(*a);
                    self.points.entry(k).or_default().insert(cell);
                    mine.points.push(k);
                }
            }
        }
        self.owned.insert(cell, mine);
    }

    pub fn clear(&mut self, cell: usize) {
        let Some(mine) = self.owned.remove(&cell) else {
            return;
        };
        for k in mine.points {
            if let Some(set) = self.points.get_mut(&k) {
                set.remove(&cell);
                if set.is_empty() {
                    self.points.remove(&k);
                }
            }
        }
        for (c, entry) in mine.ranges {
            if let Some(set) = self.columns.get_mut(&c) {
                set.remove(&entry);
                if set.is_empty() {
                    self.columns.remove(&c);
                }
            }
        }
    }

    fn direct(&self, node: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        if let Some(p) = self.points.get(&node) {
            for d in p.iter() {
                if seen.insert(*d) {
                    out.push(*d);
                }
            }
        }
        let col = node % MAX_COLS;
        let row = node / MAX_COLS;
        if let Some(ranges) = self.columns.get(&col) {
            for e in ranges.iter() {
                if e.r0 <= row && row <= e.r1 && seen.insert(e.dependent) {
                    out.push(e.dependent);
                }
            }
        }
        out
    }

    /// The affected set (`cells` plus everything that transitively depends on them) in
    /// dependency order. Members of a cycle (and what only hangs off a cycle) come last and are
    /// reported by `cyclic` until the next call.
    pub fn dependents_of(&mut self, cells: &[usize]) -> Vec<usize> {
        // Nodes in discovery order; `adj[i]` are the dependents (as keys) of `queue[i]`.
        let mut slot: HashMap<usize, usize> = HashMap::new();
        let mut queue: Vec<usize> = Vec::new();
        let mut adj: Vec<Vec<usize>> = Vec::new();
        for &c in cells {
            if let Entry::Vacant(e) = slot.entry(c) {
                e.insert(queue.len());
                queue.push(c);
                adj.push(Vec::new());
            }
        }
        let mut i = 0;
        while i < queue.len() {
            let out = self.direct(queue[i]);
            for &d in &out {
                if let Entry::Vacant(e) = slot.entry(d) {
                    e.insert(queue.len());
                    queue.push(d);
                    adj.push(Vec::new());
                }
            }
            adj[i] = out;
            i += 1;
        }
        let mut indeg = vec![0usize; queue.len()];
        for outs in &adj {
            for d in outs {
                indeg[slot[d]] += 1;
            }
        }
        let mut order = Vec::with_capacity(queue.len());
        let mut ready: Vec<usize> = (0..queue.len()).filter(|&n| indeg[n] == 0).collect();
        let mut at = 0;
        while at < ready.len() {
            let n = ready[at];
            at += 1;
            order.push(queue[n]);
            for d in &adj[n] {
                let s = slot[d];
                indeg[s] -= 1;
                if indeg[s] == 0 {
                    ready.push(s);
                }
            }
        }
        self.cycle_set = HashSet::new();
        if order.len() < queue.len() {
            for (n, d) in indeg.iter().enumerate() {
                if *d > 0 {
                    self.cycle_set.insert(queue[n]);
                    order.push(queue[n]);
                }
            }
        }
        order
    }

    /// Whether `cell` was in (or only reachable through) a cycle in the last `dependents_of`.
    pub fn cyclic(&self, cell: usize) -> bool {
        self.cycle_set.contains(&cell)
    }

    /// Direct dependents of `cell`, for tests and the model's cycle guard.
    pub fn dependents_direct(&self, cell: usize) -> Vec<usize> {
        self.direct(cell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::sheet::addr::CellAddr;

    fn k(row: usize, col: usize) -> usize {
        cell_key(CellAddr { row, col })
    }
    fn cell(row: usize, col: usize) -> FormulaRef {
        FormulaRef::Cell(CellAddr { row, col })
    }
    fn range(r0: usize, c0: usize, r1: usize, c1: usize, whole_col: bool) -> FormulaRef {
        FormulaRef::Range(RangeRef {
            from: CellAddr { row: r0, col: c0 },
            to: CellAddr { row: r1, col: c1 },
            whole_col,
        })
    }

    #[test]
    fn orders_a_chain() {
        let mut g = DepGraph::new();
        g.set_deps(k(1, 0), &[cell(0, 0)]);
        g.set_deps(k(2, 0), &[cell(1, 0)]);
        assert_eq!(g.dependents_of(&[k(0, 0)]), vec![k(0, 0), k(1, 0), k(2, 0)]);
    }

    #[test]
    fn visits_a_diamond_node_once_after_both_parents() {
        let mut g = DepGraph::new();
        g.set_deps(k(0, 1), &[cell(0, 0)]);
        g.set_deps(k(0, 2), &[cell(0, 0)]);
        g.set_deps(k(0, 3), &[cell(0, 1), cell(0, 2)]);
        let order = g.dependents_of(&[k(0, 0)]);
        assert_eq!(order.iter().filter(|n| **n == k(0, 3)).count(), 1);
        assert_eq!(order.iter().position(|n| *n == k(0, 3)), Some(3));
    }

    #[test]
    fn range_deps_hit_when_a_covered_cell_changes() {
        let mut g = DepGraph::new();
        g.set_deps(k(0, 1), &[range(0, 0, 1_048_575, 0, true)]);
        g.set_deps(k(1, 1), &[range(0, 0, 4, 0, false)]);
        assert!(g.dependents_of(&[k(499, 0)]).contains(&k(0, 1)));
        assert!(!g.dependents_of(&[k(499, 0)]).contains(&k(1, 1)));
        assert!(g.dependents_of(&[k(2, 0)]).contains(&k(1, 1)));
    }

    #[test]
    fn detects_cycles_and_recovers_when_deps_change() {
        let mut g = DepGraph::new();
        g.set_deps(k(0, 0), &[cell(0, 1)]);
        g.set_deps(k(0, 1), &[cell(0, 0)]);
        g.dependents_of(&[k(0, 0)]);
        assert!(g.cyclic(k(0, 0)));
        assert!(g.cyclic(k(0, 1)));
        g.set_deps(k(0, 0), &[]);
        g.dependents_of(&[k(0, 0)]);
        assert!(!g.cyclic(k(0, 1)));
    }

    #[test]
    fn flags_self_references() {
        let mut g = DepGraph::new();
        g.set_deps(k(0, 0), &[cell(0, 0)]);
        g.dependents_of(&[k(0, 0)]);
        assert!(g.cyclic(k(0, 0)));
    }

    #[test]
    fn clear_removes_edges_and_direct_lists_dependents() {
        let mut g = DepGraph::new();
        g.set_deps(k(0, 1), &[cell(0, 0), range(0, 0, 3, 0, false)]);
        assert_eq!(g.dependents_direct(k(0, 0)), vec![k(0, 1)]);
        g.clear(k(0, 1));
        assert!(g.dependents_direct(k(0, 0)).is_empty());
        assert_eq!(g.dependents_of(&[k(0, 0)]), vec![k(0, 0)]);
    }

    #[test]
    fn many_range_dependents_in_one_column_stay_cheap() {
        let mut g = DepGraph::new();
        for r in 0..5000 {
            g.set_deps(k(r, 1), &[range(0, 0, 10_000, 0, false)]);
        }
        for r in 0..5000 {
            g.clear(k(r, 1));
        }
        assert!(g.dependents_direct(k(1, 0)).is_empty());
    }
}
