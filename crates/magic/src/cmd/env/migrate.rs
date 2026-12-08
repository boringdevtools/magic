//! Migration of plain files.

use super::Ctx;
use super::emit::{EeError, Exit};

pub fn run(_ctx: &Ctx, _dry_run: bool, _keep_plain: bool) -> Result<(), EeError> {
    Err(EeError::new(Exit::Usage, "not implemented"))
}

pub fn one(_ctx: &Ctx, _name: &str) -> Result<(), EeError> {
    Err(EeError::new(Exit::Usage, "not implemented"))
}
