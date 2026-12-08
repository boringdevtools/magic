//! ee sync (feature onepassword).

use super::Ctx;
use super::emit::{EeError, Exit};

pub fn run(_ctx: &Ctx, _dry_run: bool) -> Result<(), EeError> {
    Err(EeError::new(Exit::Usage, "not implemented"))
}
