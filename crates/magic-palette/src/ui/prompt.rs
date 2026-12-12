//! Blitz view: prompt (title, step, label, error, choice list).
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md). The text field itself is the shared input bar.

use blitz_dom::NodeId;
use cascivo_blitz::Dom;
use palette_core::model::PromptView;
use palette_core::proto::StepKind;

pub const MAX_CHOICES: usize = 20;

pub struct PromptNodes {
    title: NodeId,
    step: NodeId,
    label: NodeId,
    err: NodeId,
    choices: Vec<NodeId>,
}

impl PromptNodes {
    pub fn lookup(dom: &Dom) -> Option<Self> {
        let choices = dom.query_all(".ch");
        (choices.len() == MAX_CHOICES).then_some(())?;
        Some(Self {
            title: dom.query("#p-title")?,
            step: dom.query("#p-step")?,
            label: dom.query("#p-label")?,
            err: dom.query("#p-err")?,
            choices,
        })
    }

    pub fn set(&mut self, dom: &mut Dom, p: &PromptView, selected: Option<usize>) {
        dom.set_text(self.title, &p.title);
        dom.set_text(self.step, &format!("Step {} of {}", p.step + 1, p.steps));
        dom.set_text(self.label, &p.label);
        dom.set_class(self.err, "off", p.error.is_none());
        dom.set_text(self.err, p.error.as_deref().unwrap_or(""));
        let choices = if p.kind == StepKind::Choice {
            &p.choices[..]
        } else {
            &[]
        };
        for (i, node) in self.choices.iter().enumerate() {
            match choices.get(i) {
                Some(c) => {
                    dom.set_attr(
                        *node,
                        "class",
                        if selected == Some(i) { "ch sel" } else { "ch" },
                    );
                    dom.set_text(*node, &c.title);
                }
                None => dom.set_attr(*node, "class", "ch off"),
            }
        }
    }
}
