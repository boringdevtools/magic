//! ee key commands: init, status, export, import, passwd, keyring, lock.
//!
//! Master keys only travel as `EEK1` text into the export file or onto the
//! `/dev/tty` alternate screen; stdout and stderr never carry them.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use age::secrecy::{ExposeSecret, SecretString};
use zeroize::Zeroizing;

use super::cli::KeyCmd;
use super::crypt;
use super::emit::{EeError, Exit};
use super::key::{self, MasterKey};
use super::keyring::{self, SecretStore};
use super::store::{self, FailPoint};
use super::unlock::{self, KeyCache, NoCache, PassphraseSource, Prompt};
use super::{Ctx, KEYID_FILE};

/// Shortest accepted passphrase, in characters.
const MIN_PASS: usize = 10;
const NOTICE: &str = "all slots lost = data lost; back up key.age or run `ee key export`";

/// One action of `ee key init`.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Step {
    Refuse,
    Generate,
    WriteSlot,
    KeyringSet,
    WriteConfig,
    Notice,
}

/// The steps of `ee key init`.
pub fn plan_init(has_slot: bool, has_keyring: bool, no_keyring: bool) -> Vec<Step> {
    if has_slot {
        return vec![Step::Refuse];
    }
    let mut steps = vec![Step::Generate, Step::WriteSlot];
    if has_keyring && !no_keyring {
        steps.push(Step::KeyringSet);
    }
    steps.push(Step::WriteConfig);
    steps.push(Step::Notice);
    steps
}

/// Passphrases from stdin, one line each.
pub(super) struct StdinPrompt;

impl Prompt for StdinPrompt {
    fn secret(&self, _label: &str) -> io::Result<Option<SecretString>> {
        let mut line = Zeroizing::new(String::new());
        if io::stdin().lock().read_line(&mut line)? == 0 {
            return Ok(None);
        }
        while line.ends_with(['\n', '\r']) {
            line.pop();
        }
        Ok(Some(SecretString::from(std::mem::take(&mut *line))))
    }
    fn choose(&self, _q: &str, _o: &[&str]) -> io::Result<Option<usize>> {
        Ok(None)
    }
}

/// No terminal: every question stays unanswered.
pub(super) struct NoPrompt;

impl Prompt for NoPrompt {
    fn secret(&self, _label: &str) -> io::Result<Option<SecretString>> {
        Ok(None)
    }
    fn choose(&self, _q: &str, _o: &[&str]) -> io::Result<Option<usize>> {
        Ok(None)
    }
}

pub(super) fn tty_ok() -> bool {
    std::env::var("MAGIC_EE_NO_TTY").map_or(true, |v| v != "1") && File::open("/dev/tty").is_ok()
}

fn err_io(e: io::Error) -> EeError {
    EeError::from(e)
}

fn fail(msg: impl Into<String>) -> EeError {
    EeError::new(Exit::Error, msg)
}

/// The OS keyring unless `MAGIC_EE_NO_KEYRING=1`.
pub fn store_from_env() -> Option<Box<dyn SecretStore>> {
    if std::env::var("MAGIC_EE_NO_KEYRING").is_ok_and(|v| v == "1") {
        return None;
    }
    keyring::os_store()
}

pub(super) fn env_key_set() -> bool {
    let set = |n| std::env::var_os(n).is_some_and(|v| !v.is_empty());
    set("MAGIC_EE_KEY") || set("MAGIC_EE_KEY_FILE")
}

fn slot_path(ctx: &Ctx) -> std::path::PathBuf {
    ctx.paths.data.join("key.age")
}

/// A new passphrase: at least `MIN_PASS` characters, confirmed on a terminal.
fn new_pass(prompt: &dyn Prompt, from_stdin: bool) -> Result<SecretString, EeError> {
    let asked = prompt
        .secret("new ee passphrase: ")
        .map_err(err_io)?
        .ok_or_else(|| {
            fail("no passphrase source: use a terminal or --passphrase-stdin (run `ee key init`)")
        })?;
    if asked.expose_secret().chars().count() < MIN_PASS {
        return Err(EeError::new(
            Exit::Usage,
            format!("passphrase needs at least {MIN_PASS} characters"),
        ));
    }
    if !from_stdin {
        let again = prompt.secret("again: ").map_err(err_io)?;
        if again.is_none_or(|a| a.expose_secret() != asked.expose_secret()) {
            return Err(fail("passphrases differ"));
        }
    }
    Ok(asked)
}

fn mk_private_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

fn write_slot(ctx: &Ctx, keys: &[MasterKey], pass: &SecretString) -> Result<(), EeError> {
    let bytes = crypt::seal_slot(keys, pass)?;
    mk_private_dir(&ctx.paths.data).map_err(err_io)?;
    store::atomic_write(&ctx.paths.data, "key.age", &bytes, FailPoint::None).map_err(err_io)
}

/// Records `id` as the store key id (config and `.ee_keyid`).
pub(super) fn record_id(ctx: &mut Ctx, id: &str) -> Result<(), EeError> {
    mk_private_dir(&ctx.paths.store).map_err(err_io)?;
    ctx.cfg.keyid = Some(id.to_string());
    store::write_state(&ctx.paths.store, "config.json", &ctx.cfg.to_json()).map_err(err_io)?;
    store::write_state(&ctx.paths.store, KEYID_FILE, &format!("{id}\n")).map_err(err_io)
}

pub(super) fn unlock_keys(
    ctx: &Ctx,
    prompt: &dyn Prompt,
    cache: &dyn KeyCache,
) -> Result<Vec<MasterKey>, EeError> {
    let chain = unlock::default_chain(&ctx.paths, &ctx.cfg, prompt);
    let refs: Vec<&dyn unlock::KeySource> = chain.iter().map(|b| &**b as _).collect();
    unlock::unlock(
        &refs,
        cache,
        ctx.cfg.keyid.as_deref(),
        ctx.cfg.cache_ttl_min,
    )
    .map_err(unlock_err)
}

fn unlock_err(e: unlock::UnlockError) -> EeError {
    let code = match e {
        unlock::UnlockError::Locked { .. } => Exit::Locked,
        unlock::UnlockError::Stopped { .. } => Exit::Error,
    };
    EeError::new(code, e.to_string())
}

/// Puts the key list into the OS keyring (`on`) or removes the item.
pub fn set_keyring(
    store: &dyn SecretStore,
    keyid: &str,
    keys: &[MasterKey],
    on: bool,
) -> Result<(), String> {
    if on {
        store.set(keyid, &key::format_list(keys))
    } else {
        store.delete(keyid)
    }
}

fn init(
    ctx: &mut Ctx,
    prompt: &dyn Prompt,
    store: Option<&dyn SecretStore>,
    no_keyring: bool,
    from_stdin: bool,
) -> Result<(), EeError> {
    let plan = plan_init(slot_path(ctx).exists(), store.is_some(), no_keyring);
    let mut keys: Vec<MasterKey> = Vec::new();
    let mut pass = None;
    for step in plan {
        match step {
            Step::Refuse => return Err(fail("key.age already exists; init is for a new store")),
            Step::Generate => {
                // Ask first so a bad passphrase creates nothing.
                pass = Some(new_pass(prompt, from_stdin)?);
                keys = vec![MasterKey::generate().map_err(err_io)?];
            }
            Step::WriteSlot => {
                write_slot(ctx, &keys, pass.as_ref().expect("passphrase asked"))?;
            }
            Step::KeyringSet => {
                if let Some(s) = store
                    && let Err(e) = set_keyring(s, &keys[0].id(), &keys, true)
                {
                    eprintln!("warning: keyring: {e}");
                }
            }
            Step::WriteConfig => record_id(ctx, &keys[0].id())?,
            Step::Notice => {
                eprintln!(
                    "key {} created in {}",
                    keys[0].id(),
                    slot_path(ctx).display()
                );
                eprintln!("{NOTICE}");
            }
        }
    }
    Ok(())
}

/// A key exists when an env key, `key_cmd` or the slot is there; otherwise
/// runs `init` on a terminal (used by `ee new`).
pub fn ensure_key(
    ctx: &mut Ctx,
    prompt: &dyn Prompt,
    store: Option<&dyn SecretStore>,
) -> Result<(), EeError> {
    if env_key_set() || ctx.cfg.key_cmd.is_some() || slot_path(ctx).exists() {
        return Ok(());
    }
    if !tty_ok() {
        return Err(fail("no key yet: run `ee key init`"));
    }
    init(ctx, prompt, store, false, false)
}

fn export(
    ctx: &Ctx,
    out: Option<&str>,
    prompt: &dyn Prompt,
    cache: &dyn KeyCache,
) -> Result<(), EeError> {
    if out.is_none() && !tty_ok() {
        return Err(fail("key export needs --out <file> or a terminal"));
    }
    let keys = unlock_keys(ctx, prompt, cache)?;
    let text = key::format_list(&keys);
    match out {
        Some(f) => {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(f)
                .map_err(|e| fail(format!("{f}: {e}")))?;
            file.write_all(text.expose_secret().as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(err_io)?;
            eprintln!("wrote {} key(s) to {f} (mode 0600)", keys.len());
        }
        None => show_on_tty(text.expose_secret()).map_err(err_io)?,
    }
    Ok(())
}

/// Alternate screen on `/dev/tty` until Enter; the screen is cleared after.
fn show_on_tty(text: &str) -> io::Result<()> {
    let mut tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
    let mut screen = Zeroizing::new(String::from("\x1b[?1049h\x1b[2J\x1b[H"));
    screen.push_str("ee master key (write it down, keep it secret):\r\n\r\n");
    for line in text.lines() {
        screen.push_str(line);
        screen.push_str("\r\n");
    }
    screen.push_str("\r\nPress Enter to clear the screen.");
    tty.write_all(screen.as_bytes())?;
    tty.flush()?;
    let mut line = String::new();
    let read = io::BufReader::new(&tty).read_line(&mut line);
    tty.write_all(b"\x1b[2J\x1b[H\x1b[?1049l")?;
    tty.flush()?;
    read.map(|_| ())
}

fn import(
    ctx: &mut Ctx,
    from: &str,
    prompt: &dyn Prompt,
    store: Option<&dyn SecretStore>,
    from_stdin: bool,
) -> Result<(), EeError> {
    if slot_path(ctx).exists() {
        return Err(fail("key.age already exists; import is for a new machine"));
    }
    let mut text = Zeroizing::new(String::new());
    File::open(from)
        .and_then(|f| f.take(64 << 10).read_to_string(&mut text))
        .map_err(|e| fail(format!("{from}: {e}")))?;
    let keys = match key::parse_list(&text) {
        Ok(k) if !k.is_empty() => k,
        _ => return Err(fail(format!("{from}: not a key list"))),
    };
    let id = keys[0].id();
    let pass = new_pass(prompt, from_stdin)?;
    write_slot(ctx, &keys, &pass)?;
    if let Some(s) = store
        && let Err(e) = set_keyring(s, &id, &keys, true)
    {
        eprintln!("warning: keyring: {e}");
    }
    match ctx.cfg.keyid.clone() {
        Some(old) if old != id => {
            eprintln!("warning: store key id is {old}, imported key is {id}; config left unchanged")
        }
        _ => record_id(ctx, &id)?,
    }
    eprintln!("imported key {id} into {}", slot_path(ctx).display());
    Ok(())
}

fn passwd(ctx: &Ctx, prompt: &dyn Prompt, from_stdin: bool) -> Result<(), EeError> {
    let slot = slot_path(ctx);
    if !slot.exists() {
        return Err(fail("no key.age: run `ee key init`"));
    }
    let source = PassphraseSource::new(slot, prompt);
    let chain: [&dyn unlock::KeySource; 1] = [&source];
    let keys = unlock::unlock(&chain, &NoCache, None, 0).map_err(unlock_err)?;
    let pass = new_pass(prompt, from_stdin)?;
    write_slot(ctx, &keys, &pass)?;
    eprintln!("passphrase changed; the files are untouched");
    Ok(())
}

fn status(ctx: &Ctx, store: Option<&dyn SecretStore>, cache: &dyn KeyCache) {
    let id = ctx
        .cfg
        .keyid
        .clone()
        .or_else(|| {
            fs::read_to_string(ctx.paths.store.join(KEYID_FILE))
                .ok()
                .map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty());
    eprintln!("key id: {}", id.as_deref().unwrap_or("none"));
    eprintln!("slots:");
    let env = if std::env::var_os("MAGIC_EE_KEY_FILE").is_some_and(|v| !v.is_empty()) {
        "MAGIC_EE_KEY_FILE set"
    } else if std::env::var_os("MAGIC_EE_KEY").is_some_and(|v| !v.is_empty()) {
        "MAGIC_EE_KEY set"
    } else {
        "not set"
    };
    eprintln!("  env: {env}");
    let cached = id.as_deref().is_some_and(|i| cache.get(i).is_some());
    eprintln!("  cache: {}", if cached { "unlocked" } else { "empty" });
    let ring = match (store, id.as_deref()) {
        (None, _) => "off (disabled or not built)".to_string(),
        (_, None) => "no key id".to_string(),
        (Some(s), Some(i)) => match s.get(i) {
            Ok(Some(_)) => "present".to_string(),
            Ok(None) => "absent".to_string(),
            Err(e) => format!("unavailable ({e})"),
        },
    };
    eprintln!("  keyring: {ring}");
    let cmd = if ctx.cfg.key_cmd.is_some() {
        "configured"
    } else {
        "not configured"
    };
    eprintln!("  key_cmd: {cmd}");
    let slot = if slot_path(ctx).exists() {
        "present"
    } else {
        "absent"
    };
    eprintln!("  key.age: {slot}");
}

pub fn run(
    ctx: &mut Ctx,
    cmd: KeyCmd,
    prompt: &dyn Prompt,
    store: Option<&dyn SecretStore>,
    cache: &dyn KeyCache,
) -> Result<(), EeError> {
    let pick = |stdin: bool| -> &dyn Prompt {
        if stdin {
            &StdinPrompt
        } else if tty_ok() {
            prompt
        } else {
            &NoPrompt
        }
    };
    match cmd {
        KeyCmd::Init {
            no_keyring,
            passphrase_stdin,
        } => init(
            ctx,
            pick(passphrase_stdin),
            store,
            no_keyring,
            passphrase_stdin,
        ),
        KeyCmd::Status => {
            status(ctx, store, cache);
            Ok(())
        }
        KeyCmd::Export {
            out,
            passphrase_stdin,
        } => export(ctx, out.as_deref(), pick(passphrase_stdin), cache),
        KeyCmd::Import {
            from,
            passphrase_stdin,
        } => import(ctx, &from, pick(passphrase_stdin), store, passphrase_stdin),
        KeyCmd::Passwd { passphrase_stdin } => {
            passwd(ctx, pick(passphrase_stdin), passphrase_stdin)
        }
        KeyCmd::Keyring(on) => {
            let Some(s) = store else {
                return Err(fail("no OS keyring (disabled or not built in)"));
            };
            let keys = unlock_keys(ctx, pick(false), cache)?;
            let id = ctx.cfg.keyid.clone().unwrap_or_else(|| keys[0].id());
            set_keyring(s, &id, &keys, on).map_err(|e| fail(format!("keyring: {e}")))?;
            eprintln!("keyring {}", if on { "on" } else { "off" });
            Ok(())
        }
        KeyCmd::Rotate { .. } | KeyCmd::Store { .. } => {
            Err(EeError::new(Exit::Usage, "not implemented"))
        }
    }
}

/// Drops the cached key list.
pub fn lock(ctx: &Ctx, cache: &dyn KeyCache) -> Result<(), EeError> {
    let id = ctx.store_key_id();
    if id != "unknown" {
        cache.clear(&id);
    }
    eprintln!("locked");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::*;

    #[derive(Default)]
    struct MemStore(RefCell<HashMap<String, String>>);

    impl SecretStore for MemStore {
        fn get(&self, id: &str) -> Result<Option<SecretString>, String> {
            Ok(self.0.borrow().get(id).cloned().map(SecretString::from))
        }
        fn set(&self, id: &str, v: &SecretString) -> Result<(), String> {
            self.0
                .borrow_mut()
                .insert(id.into(), v.expose_secret().to_string());
            Ok(())
        }
        fn delete(&self, id: &str) -> Result<(), String> {
            self.0.borrow_mut().remove(id);
            Ok(())
        }
    }

    #[test]
    fn plan_init_table() {
        use Step::*;
        assert_eq!(plan_init(true, true, false), vec![Refuse]);
        assert_eq!(plan_init(true, false, true), vec![Refuse]);
        assert_eq!(
            plan_init(false, true, false),
            vec![Generate, WriteSlot, KeyringSet, WriteConfig, Notice]
        );
        assert_eq!(
            plan_init(false, true, true),
            vec![Generate, WriteSlot, WriteConfig, Notice]
        );
        assert_eq!(
            plan_init(false, false, false),
            vec![Generate, WriteSlot, WriteConfig, Notice]
        );
    }

    #[test]
    fn keyring_on_off() {
        let mem = MemStore::default();
        let keys = vec![MasterKey::from_bytes([7; 32])];
        let id = keys[0].id();
        set_keyring(&mem, &id, &keys, true).unwrap();
        let got = mem.get(&id).unwrap().unwrap();
        assert_eq!(got.expose_secret(), key::format_list(&keys).expose_secret());
        set_keyring(&mem, &id, &keys, false).unwrap();
        assert!(mem.get(&id).unwrap().is_none());
    }
}
