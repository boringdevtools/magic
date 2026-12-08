//! ee new and ee edit with safe temp files.

use super::Ctx;
use super::emit::{EeError, Exit};

pub fn run_new(_ctx: &Ctx, _name: &str) -> Result<(), EeError> {
    Err(EeError::new(Exit::Usage, "not implemented"))
}

pub fn run_edit(_ctx: &Ctx, _name: Option<&str>) -> Result<(), EeError> {
    Err(EeError::new(Exit::Usage, "not implemented"))
}
