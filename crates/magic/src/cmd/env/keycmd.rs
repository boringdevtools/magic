//! ee key commands.

use super::Ctx;
use super::cli::KeyCmd;
use super::emit::{EeError, Exit};
use super::unlock::{KeyCache, Prompt};

pub fn run(
    _ctx: &Ctx,
    _cmd: KeyCmd,
    _prompt: &dyn Prompt,
    _cache: &dyn KeyCache,
) -> Result<(), EeError> {
    Err(EeError::new(Exit::Usage, "not implemented"))
}

pub fn lock(_ctx: &Ctx, _cache: &dyn KeyCache) -> Result<(), EeError> {
    Err(EeError::new(Exit::Usage, "not implemented"))
}

/// Stub: a key exists when an env key is set or the slot file is there.
pub fn ensure_key(ctx: &Ctx) -> Result<(), EeError> {
    let env = |n| std::env::var_os(n).is_some_and(|v| !v.is_empty());
    if env("MAGIC_EE_KEY") || env("MAGIC_EE_KEY_FILE") || ctx.paths.data.join("key.age").exists() {
        return Ok(());
    }
    Err(EeError::new(Exit::Error, "no key yet: run `ee key init`"))
}
