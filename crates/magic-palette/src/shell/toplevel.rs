//! Editor window on both shells.
//!
//! Owner: T3.3 (docs/plans/palette-3-plan.md). Filled by T3.3.

use anyhow::{Result, bail};

use super::Toplevel;

/// Open the editor for `spec` (T3.3).
pub fn open(spec: &Toplevel) -> Result<()> {
    bail!("editor window {:?}: not implemented yet (T3.3)", spec.title)
}

/// Close the editor if open.
pub fn close() {}
