//! Blitz view: prompt (title, label, error, choice list; the step counter is the bar's `#cnt`).
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md). The text field itself is the shared input bar.

use blitz_dom::NodeId;
use cascivo_blitz::Dom;
use palette_core::model::PromptView;
use palette_core::proto::StepKind;

pub const MAX_CHOICES: usize = 20;

pub struct PromptNodes {
    title: NodeId,
    label: NodeId,
    err: NodeId,
    /// (choice row, its text node).
    choices: Vec<(NodeId, NodeId)>,
}

impl PromptNodes {
    pub fn lookup(dom: &Dom) -> Option<Self> {
        let choices: Vec<(NodeId, NodeId)> = dom
            .query_all(".ch")
            .into_iter()
            .filter_map(|n| Some((n, dom.query_in(n, ".ct")?)))
            .collect();
        (choices.len() == MAX_CHOICES).then_some(())?;
        Some(Self {
            title: dom.query("#p-title")?,
            label: dom.query("#p-label")?,
            err: dom.query("#p-err")?,
            choices,
        })
    }

    pub fn set(&mut self, dom: &mut Dom, p: &PromptView, selected: Option<usize>) {
        dom.set_text(self.title, &p.title);
        dom.set_text(self.label, &p.label);
        dom.set_class(self.err, "off", p.error.is_none());
        dom.set_text(self.err, p.error.as_deref().unwrap_or(""));
        let choices = if p.kind == StepKind::Choice {
            &p.choices[..]
        } else {
            &[]
        };
        for (i, (node, text)) in self.choices.iter().enumerate() {
            match choices.get(i) {
                Some(c) => {
                    dom.set_attr(
                        *node,
                        "class",
                        if selected == Some(i) { "ch sel" } else { "ch" },
                    );
                    dom.set_text(*text, &c.title);
                }
                None => dom.set_attr(*node, "class", "ch off"),
            }
        }
    }
}
