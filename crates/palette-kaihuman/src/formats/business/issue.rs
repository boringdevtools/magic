//! Issuing documents (REF formats/business/issue.ts). The issue flow itself (freezing drafts,
//! numbering, credit notes) has no caller in the capture closure and is not ported; this file
//! holds only what the actions share from it: `TextChanges` and the `Action` result.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md).

use std::collections::BTreeMap;

use super::validate_kit::{Issue, Res};

/// Files to write by repo-relative path; `None` deletes the file.
pub type TextChanges = BTreeMap<String, Option<String>>;

/// What an action wants committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionOutput {
    pub changes: TextChanges,
    pub message: String,
}

/// `Result<{ changes, message }>` of the TS actions.
pub type Action = Res<ActionOutput>;

/// A single-issue refusal.
pub fn refuse(path: &str, message: impl Into<String>) -> Vec<Issue> {
    vec![Issue::new(path, message)]
}
