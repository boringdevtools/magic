//! magic env exec.

use super::Ctx;
use super::emit::{EeError, Exit};

pub fn run(_ctx: &Ctx, _names: &[String], _cmd: &[String]) -> Result<(), EeError> {
    Err(EeError::new(Exit::Usage, "not implemented"))
}
