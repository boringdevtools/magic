//! Key rotation.

use super::Ctx;
use super::emit::{EeError, Exit};

pub fn run(_ctx: &Ctx) -> Result<(), EeError> {
    Err(EeError::new(Exit::Usage, "not implemented"))
}
