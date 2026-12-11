//! ee rm and ee mv.

use std::fs;

use zeroize::Zeroizing;

use super::edit::{busy, wipe_file};
use super::emit::{EeError, Exit};
use super::store::{self, FailPoint, Kind};
use super::unlock::{self, TtyPrompt};
use super::{Ctx, crypt, err_io};

fn no_such(name: &str) -> EeError {
    EeError::new(
        Exit::Error,
        format!("no env file named {name:?} (try `ee ls`)"),
    )
}

fn sync_dir(ctx: &Ctx) {
    let _ = fs::File::open(&ctx.paths.store).and_then(|d| d.sync_all());
}

pub fn run_rm(ctx: &mut Ctx, name: &str) -> Result<(), EeError> {
    let kind = ctx.entry(name).ok_or_else(|| no_such(name))?.kind;
    let _lock = store::lock(&ctx.paths.store, name).map_err(|e| busy(name, e))?;
    let file = match kind {
        Kind::Age => ctx.paths.store.join(format!("{name}.age")),
        Kind::Plain => ctx.paths.store.join(name),
    };
    fs::remove_file(&file).map_err(err_io)?;
    sync_dir(ctx);
    ctx.reload();
    #[cfg(feature = "onepassword")]
    super::sync::tombstone(ctx, name);
    eprintln!("removed {name}");
    Ok(())
}

/// Renames by re-sealing under the new name (the name is part of the
/// ciphertext); a plain source ends up encrypted.
pub fn run_mv(ctx: &mut Ctx, old: &str, new: &str) -> Result<(), EeError> {
    if !store::new_target_name(new) {
        return Err(EeError::new(
            Exit::Usage,
            format!("{new:?} is not a usable name"),
        ));
    }
    let kind = ctx.entry(old).ok_or_else(|| no_such(old))?.kind;
    let taken =
        |ctx: &Ctx| ctx.entry(new).is_some() || ctx.paths.store.join(format!("{new}.age")).exists();
    if taken(ctx) {
        return Err(EeError::new(Exit::Error, format!("{new} already exists")));
    }
    let prompt = TtyPrompt;
    // fixed order, so two movers cannot deadlock (locks do not wait anyway)
    let (first, second) = if old < new { (old, new) } else { (new, old) };
    let _l1 = store::lock(&ctx.paths.store, first).map_err(|e| busy(first, e))?;
    let _l2 = store::lock(&ctx.paths.store, second).map_err(|e| busy(second, e))?;
    if taken(ctx) {
        return Err(EeError::new(Exit::Error, format!("{new} already exists")));
    }
    let keys = super::unlock_keys(ctx, &prompt)?;
    let content = match kind {
        Kind::Age => {
            let bytes = fs::read(ctx.paths.store.join(format!("{old}.age"))).map_err(err_io)?;
            match crypt::open(old, &bytes, &keys) {
                Ok((c, _)) => c,
                Err(e) => {
                    let msg = unlock::explain(&e, &ctx.store_key_id(), &keys[0].id());
                    return Err(EeError {
                        msg,
                        ..EeError::from(e)
                    });
                }
            }
        }
        Kind::Plain => Zeroizing::new(fs::read(ctx.paths.store.join(old)).map_err(err_io)?),
    };
    let sealed = crypt::seal(new, &content, &keys[0])?;
    let target = format!("{new}.age");
    store::atomic_write(&ctx.paths.store, &target, &sealed, FailPoint::None).map_err(err_io)?;
    // read back before the source goes
    let back = fs::read(ctx.paths.store.join(&target)).map_err(err_io)?;
    crypt::open(new, &back, &keys)?;
    match kind {
        Kind::Age => fs::remove_file(ctx.paths.store.join(format!("{old}.age"))).map_err(err_io)?,
        Kind::Plain => wipe_file(&ctx.paths.store.join(old)),
    }
    sync_dir(ctx);
    ctx.reload();
    #[cfg(feature = "onepassword")]
    super::sync::tombstone(ctx, old);
    eprintln!("moved {old} to {new}");
    Ok(())
}
