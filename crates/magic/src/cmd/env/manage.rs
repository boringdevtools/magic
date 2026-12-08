//! ee rm and ee mv.

use super::Ctx;
use super::emit::{EeError, Exit};

pub fn run_rm(_ctx: &Ctx, _name: &str) -> Result<(), EeError> {
    Err(EeError::new(Exit::Usage, "not implemented"))
}

pub fn run_mv(_ctx: &Ctx, _old: &str, _new: &str) -> Result<(), EeError> {
    Err(EeError::new(Exit::Usage, "not implemented"))
}
