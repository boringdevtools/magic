//! Key rotation (`ee key rotate`), the state machine of 2.4:
//! (1) slots := `[new, old]`; (2) each file: decrypt, encrypt with new, atomic
//! replace; (3) verify every file opens with new; (4) slots := `[new]`.
//! The state lives in the slots and the files themselves, so an interrupted
//! run is resumed by running again; every file opens at every point.

use std::fs;
use std::io;

use age::secrecy::{ExposeSecret, SecretString};

use super::crypt::{self, CryptError};
use super::emit::{EeError, Exit};
use super::key::{self, MasterKey};
use super::keycmd;
use super::keyring::SecretStore;
use super::store::{self, FailPoint, Kind};
use super::unlock::{self, KeyCache, Prompt};
use super::{Ctx, KEYID_FILE};

/// Passphrase tries for `key.age`.
const PASS_TRIES: usize = 3;
/// Store-wide rotation lock `..rotate.lock`; stored names never start with `.`,
/// so it cannot clash with a file lock.
const ROTATE_LOCK: &str = ".rotate";

/// One step of a rotation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    AddNew,
    Reencrypt(String),
    Verify,
    DropOld,
    Done,
}

/// What a run knows: slot size, files still on an old key, progress flags.
#[derive(Debug, Default)]
pub struct State {
    /// Keys in the slots (current first).
    pub keys: usize,
    /// Files that open only with a key other than the first.
    pub on_old: Vec<String>,
    /// A new key was added (this run or an interrupted earlier one).
    pub started: bool,
    pub verified: bool,
}

pub fn next_step(s: &State) -> Step {
    if s.keys <= 1 {
        return if s.started { Step::Done } else { Step::AddNew };
    }
    match s.on_old.first() {
        Some(name) => Step::Reencrypt(name.clone()),
        None if !s.verified => Step::Verify,
        None => Step::DropOld,
    }
}

/// Slots and files, abstracted for tests.
pub trait RotateIo {
    type Guard;
    /// The key list every slot holds (current first).
    fn slots(&self) -> Vec<MasterKey>;
    /// Writes `keys` into every slot.
    fn set_slots(&mut self, keys: &[MasterKey]) -> Result<(), EeError>;
    /// Names of the encrypted files.
    fn files(&self) -> Result<Vec<String>, EeError>;
    fn lock(&self, name: &str) -> Result<Self::Guard, EeError>;
    /// `None` when the file is gone.
    fn read(&self, name: &str) -> Result<Option<Vec<u8>>, EeError>;
    fn write(&mut self, name: &str, bytes: &[u8]) -> Result<(), EeError>;
    /// Resumed run: brings the keyring item and the recorded key id in line
    /// with `keys[0]` (an earlier run may have stopped inside `set_slots`).
    fn resync(&mut self, keys: &[MasterKey]) -> Result<(), EeError>;
}

/// Keyring part of a slot update: writes the item of `keys[0]`; only when that
/// worked, deletes the items of keys that left the list (none in AddNew, the
/// old key in DropOld). Returns warnings.
fn update_ring(s: &dyn SecretStore, prev: &[MasterKey], keys: &[MasterKey]) -> Vec<String> {
    let id = keys[0].id();
    if let Err(e) = keycmd::set_keyring(s, &id, keys, true) {
        return vec![e];
    }
    let keep: Vec<String> = keys.iter().map(MasterKey::id).collect();
    prev.iter()
        .map(MasterKey::id)
        .filter(|old| !keep.contains(old))
        .filter_map(|old| s.delete(&old).err())
        .collect()
}

/// Resume: the keyring item of `keys[0]` (when a keyring slot is in use) is
/// rewritten unless it already holds `keys`; then the recorded id is fixed.
/// Keyring first, so the id never points at a missing item. Returns warnings.
fn resync_ids(
    ring: Option<&dyn SecretStore>,
    recorded: Option<&str>,
    keys: &[MasterKey],
    record: &mut dyn FnMut(&str) -> Result<(), EeError>,
) -> Result<Vec<String>, EeError> {
    let id = keys[0].id();
    let mut warn = Vec::new();
    if let Some(s) = ring {
        let want = key::format_list(keys);
        let same = matches!(s.get(&id), Ok(Some(v)) if v.expose_secret() == want.expose_secret());
        if !same && let Err(e) = keycmd::set_keyring(s, &id, keys, true) {
            warn.push(e);
        }
    }
    if recorded != Some(id.as_str()) {
        record(&id)?;
    }
    Ok(warn)
}

fn dup(k: &MasterKey) -> MasterKey {
    MasterKey::parse(k.to_text().expose_secret()).expect("a key parses its own text")
}

fn dup_all(keys: &[MasterKey]) -> Vec<MasterKey> {
    keys.iter().map(dup).collect()
}

fn stopped(name: &str, e: CryptError) -> EeError {
    let base = EeError::from(e);
    EeError::new(
        base.code,
        format!("{name}: {}; rotation stopped, no key dropped", base.msg),
    )
}

/// Names of the files that do not open with `keys[0]`; an error when a file
/// opens with none of `keys`.
fn on_old(io: &impl RotateIo, keys: &[MasterKey]) -> Result<Vec<String>, EeError> {
    let mut old = Vec::new();
    for name in io.files()? {
        let Some(bytes) = io.read(&name)? else {
            continue;
        };
        match crypt::open(&name, &bytes, keys) {
            Ok((_, 0)) => {}
            Ok(_) => old.push(name),
            Err(e) => return Err(stopped(&name, e)),
        }
    }
    Ok(old)
}

/// Re-encrypts `name` with the first slot key; `false` when it already was.
fn reencrypt(io: &mut impl RotateIo, name: &str) -> Result<bool, EeError> {
    let keys = io.slots();
    let _guard = io.lock(name)?;
    let Some(bytes) = io.read(name)? else {
        return Ok(false);
    };
    let (content, idx) = crypt::open(name, &bytes, &keys).map_err(|e| stopped(name, e))?;
    if idx == 0 {
        return Ok(false);
    }
    let sealed = crypt::seal(name, &content, &keys[0]).map_err(|e| stopped(name, e))?;
    io.write(name, &sealed)?;
    Ok(true)
}

/// Every file opens with the first slot key alone.
fn verify(io: &impl RotateIo) -> Result<(), EeError> {
    let keys = io.slots();
    for name in io.files()? {
        let Some(bytes) = io.read(&name)? else {
            continue;
        };
        if let Err(e) = crypt::open(&name, &bytes, &keys[..1]) {
            return Err(EeError::new(
                Exit::Error,
                format!(
                    "{name} does not open with the new key ({e}); the old key stays, \
                     run `ee key rotate` again"
                ),
            ));
        }
    }
    Ok(())
}

/// Runs the rotation to the end; `hook` sees every finished step (a failing
/// hook imitates a crash). Returns the number of files re-encrypted.
pub fn drive(
    io: &mut impl RotateIo,
    hook: &mut dyn FnMut(&Step) -> Result<(), EeError>,
) -> Result<usize, EeError> {
    let keys = io.slots();
    if keys.is_empty() {
        return Err(EeError::new(Exit::Error, "key.age holds no key"));
    }
    // Every file must open before anything changes.
    let old = on_old(io, &keys)?;
    let resumed = keys.len() > 1;
    if resumed {
        io.resync(&keys)?;
    }
    let mut st = State {
        keys: keys.len(),
        on_old: if resumed { old } else { Vec::new() },
        started: resumed,
        verified: false,
    };
    let mut done = 0;
    loop {
        let step = next_step(&st);
        match &step {
            Step::Done => return Ok(done),
            Step::AddNew => {
                let mut list = vec![MasterKey::generate().map_err(EeError::from)?];
                list.extend(dup_all(&io.slots()));
                io.set_slots(&list)?;
                st.keys = list.len();
                st.started = true;
                st.on_old = io.files()?;
            }
            Step::Reencrypt(name) => {
                if reencrypt(io, name)? {
                    done += 1;
                }
                st.on_old.remove(0);
            }
            Step::Verify => {
                verify(io)?;
                st.verified = true;
            }
            Step::DropOld => {
                // Hold every file lock so no writer slips in between the
                // last check and dropping the old key.
                let _guards = io
                    .files()?
                    .iter()
                    .map(|n| io.lock(n))
                    .collect::<Result<Vec<_>, _>>()?;
                verify(io)?;
                let first = dup(&io.slots()[0]);
                io.set_slots(std::slice::from_ref(&first))?;
                st.keys = 1;
            }
        }
        hook(&step)?;
    }
}

/// The real slots: `key.age`, the OS keyring item (when it existed), the cache.
struct RealIo<'a> {
    ctx: &'a mut Ctx,
    keys: Vec<MasterKey>,
    pass: SecretString,
    ring: Option<&'a dyn SecretStore>,
    cache: Box<dyn KeyCache>,
}

impl RotateIo for RealIo<'_> {
    type Guard = store::Lock;

    fn slots(&self) -> Vec<MasterKey> {
        dup_all(&self.keys)
    }

    fn set_slots(&mut self, keys: &[MasterKey]) -> Result<(), EeError> {
        let bytes = crypt::seal_slot(keys, &self.pass)?;
        store::atomic_write(&self.ctx.paths.data, "key.age", &bytes, FailPoint::None)?;
        let id = keys[0].id();
        if let Some(s) = self.ring {
            for e in update_ring(s, &self.keys, keys) {
                eprintln!("warning: keyring: {e}");
            }
        }
        for k in self.keys.iter().chain(keys) {
            self.cache.clear(&k.id());
        }
        keycmd::record_id(self.ctx, &id)?;
        self.keys = dup_all(keys);
        Ok(())
    }

    fn resync(&mut self, keys: &[MasterKey]) -> Result<(), EeError> {
        let file = fs::read_to_string(self.ctx.paths.store.join(KEYID_FILE)).unwrap_or_default();
        let recorded = self
            .ctx
            .cfg
            .keyid
            .clone()
            .filter(|id| id.as_str() == file.trim());
        let ctx = &mut *self.ctx;
        let warn = resync_ids(self.ring, recorded.as_deref(), keys, &mut |id| {
            keycmd::record_id(ctx, id)
        })?;
        for e in warn {
            eprintln!("warning: keyring: {e}");
        }
        Ok(())
    }

    fn files(&self) -> Result<Vec<String>, EeError> {
        let (entries, _) = store::list(&self.ctx.paths.store)?;
        Ok(entries
            .into_iter()
            .filter(|e| e.kind == Kind::Age)
            .map(|e| e.name)
            .collect())
    }

    fn lock(&self, name: &str) -> Result<store::Lock, EeError> {
        store::lock(&self.ctx.paths.store, name)
            .map_err(|e| EeError::new(Exit::Error, format!("{name}: {e}")))
    }

    fn read(&self, name: &str) -> Result<Option<Vec<u8>>, EeError> {
        match fs::read(self.ctx.paths.store.join(format!("{name}.age"))) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(EeError::new(Exit::Error, format!("{name}: {e}"))),
        }
    }

    fn write(&mut self, name: &str, bytes: &[u8]) -> Result<(), EeError> {
        store::atomic_write(
            &self.ctx.paths.store,
            &format!("{name}.age"),
            bytes,
            FailPoint::None,
        )
        .map_err(|e| EeError::new(Exit::Error, format!("{name}: {e}")))
    }
}

/// The key list of `key.age` and the passphrase that opened it.
fn open_slot(file: &[u8], prompt: &dyn Prompt) -> Result<(Vec<MasterKey>, SecretString), EeError> {
    for i in 0..PASS_TRIES {
        let label = if i == 0 {
            "ee passphrase: "
        } else {
            "wrong passphrase, try again: "
        };
        let Some(pass) = prompt.secret(label)? else {
            break;
        };
        match crypt::open_slot(file, &pass) {
            Ok(keys) if !keys.is_empty() => return Ok((keys, pass)),
            Ok(_) => return Err(EeError::new(Exit::Error, "key.age holds no key")),
            Err(CryptError::Decrypt) => {}
            Err(e) => return Err(EeError::new(Exit::Error, format!("key.age: {e}"))),
        }
    }
    Err(EeError::new(
        Exit::Locked,
        "key.age not unlocked: wrong or no passphrase (use a terminal or --passphrase-stdin)",
    ))
}

pub fn run(ctx: &mut Ctx, passphrase_stdin: bool, prompt: &dyn Prompt) -> Result<(), EeError> {
    if ctx.cfg.key_cmd.is_some() {
        return Err(EeError::new(
            Exit::Error,
            "key_cmd is configured and ee cannot change the key it returns: remove key_cmd \
             from config.json, rotate, then point key_cmd at the new key (`ee key export`)",
        ));
    }
    let slot = ctx.paths.data.join("key.age");
    if !slot.exists() {
        let msg = if keycmd::env_key_set() {
            "no slot to update: the key comes only from MAGIC_EE_KEY or MAGIC_EE_KEY_FILE; \
             replace that key by hand (rotation needs key.age from `ee key init`)"
        } else {
            "no key.age: run `ee key init`"
        };
        return Err(EeError::new(Exit::Error, msg));
    }
    for e in ctx.entries.iter().filter(|e| e.kind == Kind::Plain) {
        eprintln!("{}: plain, run ee migrate", e.name);
    }
    let prompt: &dyn Prompt = if passphrase_stdin {
        &keycmd::StdinPrompt
    } else if keycmd::tty_ok() {
        prompt
    } else {
        &keycmd::NoPrompt
    };
    // One rotation at a time; key.age is read only under this lock.
    let _rotate = store::lock(&ctx.paths.store, ROTATE_LOCK).map_err(|e| {
        EeError::new(
            Exit::Error,
            format!("another ee key rotate is running ({e})"),
        )
    })?;
    let file = fs::read(&slot)?;
    let (keys, pass) = open_slot(&file, prompt)?;
    let os = keycmd::store_from_env();
    // Only a keyring item that already exists is a slot to update.
    let ring = os
        .as_deref()
        .filter(|s| keys.iter().any(|k| matches!(s.get(&k.id()), Ok(Some(_)))));
    let cache = unlock::default_cache(ctx.cfg.cache_ttl_min);
    let mut io = RealIo {
        ctx,
        keys,
        pass,
        ring,
        cache,
    };
    let n = drive(&mut io, &mut |step| {
        match step {
            Step::AddNew => eprintln!("new key added to the slots"),
            Step::Reencrypt(name) => eprintln!("re-encrypted {name}"),
            Step::Verify => eprintln!("every file opens with the new key"),
            Step::DropOld => eprintln!("old key dropped from the slots"),
            Step::Done => {}
        }
        Ok(())
    })?;
    let id = io.keys[0].id();
    eprintln!("rotated to key {id}; {n} file(s) re-encrypted");
    eprintln!("back up again: key.age (same passphrase) or `ee key export`; old exports are void");
    if keycmd::env_key_set() {
        eprintln!("warning: MAGIC_EE_KEY or MAGIC_EE_KEY_FILE still holds the old key; replace it");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, HashMap};

    use super::*;

    fn k(b: u8) -> MasterKey {
        MasterKey::from_bytes([b; 32])
    }

    /// Slots and files in memory; `bad_write` stores junk for that name.
    #[derive(Default)]
    struct MemIo {
        slots: Vec<MasterKey>,
        files: BTreeMap<String, Vec<u8>>,
        bad_write: Option<String>,
        resynced: Vec<String>,
    }

    impl RotateIo for MemIo {
        type Guard = ();
        fn slots(&self) -> Vec<MasterKey> {
            dup_all(&self.slots)
        }
        fn set_slots(&mut self, keys: &[MasterKey]) -> Result<(), EeError> {
            self.slots = dup_all(keys);
            Ok(())
        }
        fn files(&self) -> Result<Vec<String>, EeError> {
            Ok(self.files.keys().cloned().collect())
        }
        fn lock(&self, _name: &str) -> Result<(), EeError> {
            Ok(())
        }
        fn read(&self, name: &str) -> Result<Option<Vec<u8>>, EeError> {
            Ok(self.files.get(name).cloned())
        }
        fn write(&mut self, name: &str, bytes: &[u8]) -> Result<(), EeError> {
            let bytes = if self.bad_write.as_deref() == Some(name) {
                b"junk".to_vec()
            } else {
                bytes.to_vec()
            };
            self.files.insert(name.into(), bytes);
            Ok(())
        }
        fn resync(&mut self, keys: &[MasterKey]) -> Result<(), EeError> {
            self.resynced.push(keys[0].id());
            Ok(())
        }
    }

    /// A keyring in memory that logs its writes into `log`.
    struct Ring<'a> {
        items: RefCell<HashMap<String, String>>,
        log: &'a RefCell<Vec<String>>,
        fail_set: bool,
    }

    impl<'a> Ring<'a> {
        fn new(log: &'a RefCell<Vec<String>>) -> Self {
            Ring {
                items: RefCell::default(),
                log,
                fail_set: false,
            }
        }
        fn put(&self, keys: &[MasterKey]) {
            self.items.borrow_mut().insert(
                keys[0].id(),
                key::format_list(keys).expose_secret().to_string(),
            );
        }
        fn holds(&self, keys: &[MasterKey]) -> bool {
            self.items.borrow().get(&keys[0].id()).map(String::as_str)
                == Some(key::format_list(keys).expose_secret())
        }
    }

    impl SecretStore for Ring<'_> {
        fn get(&self, id: &str) -> Result<Option<SecretString>, String> {
            Ok(self.items.borrow().get(id).cloned().map(SecretString::from))
        }
        fn set(&self, id: &str, v: &SecretString) -> Result<(), String> {
            if self.fail_set {
                return Err("set failed".into());
            }
            self.log.borrow_mut().push(format!("set {id}"));
            self.items
                .borrow_mut()
                .insert(id.into(), v.expose_secret().to_string());
            Ok(())
        }
        fn delete(&self, id: &str) -> Result<(), String> {
            self.log.borrow_mut().push(format!("delete {id}"));
            self.items.borrow_mut().remove(id);
            Ok(())
        }
    }

    #[test]
    fn update_ring_drops_old_only_in_drop_old() {
        let log = RefCell::default();
        let ring = Ring::new(&log);
        ring.put(&[k(7)]);
        let both = [k(9), k(7)];
        assert!(update_ring(&ring, &[k(7)], &both).is_empty());
        assert!(ring.holds(&both));
        assert!(ring.holds(&[k(7)]), "AddNew keeps the old item");
        assert!(update_ring(&ring, &both, &[k(9)]).is_empty());
        assert!(ring.holds(&[k(9)]));
        assert!(ring.get(&k(7).id()).unwrap().is_none());
    }

    #[test]
    fn update_ring_failed_set_deletes_nothing() {
        let log = RefCell::default();
        let mut ring = Ring::new(&log);
        ring.put(&[k(7)]);
        ring.fail_set = true;
        let warn = update_ring(&ring, &[k(9), k(7)], &[k(9)]);
        assert_eq!(warn.len(), 1);
        assert!(log.borrow().is_empty(), "{:?}", log.borrow());
        assert!(ring.holds(&[k(7)]));
    }

    fn recorder(log: &RefCell<Vec<String>>) -> impl FnMut(&str) -> Result<(), EeError> + '_ {
        move |id| {
            log.borrow_mut().push(format!("record {id}"));
            Ok(())
        }
    }

    #[test]
    fn resync_fixes_keyring_then_id() {
        let log = RefCell::default();
        let ring = Ring::new(&log);
        ring.put(&[k(7)]);
        let both = [k(9), k(7)];
        let warn = resync_ids(Some(&ring), Some(&k(7).id()), &both, &mut recorder(&log)).unwrap();
        assert!(warn.is_empty());
        assert_eq!(
            *log.borrow(),
            vec![
                format!("set {}", k(9).id()),
                format!("record {}", k(9).id())
            ]
        );
        assert!(ring.holds(&both));
        // Already in line: nothing written.
        log.borrow_mut().clear();
        resync_ids(Some(&ring), Some(&k(9).id()), &both, &mut recorder(&log)).unwrap();
        assert!(log.borrow().is_empty(), "{:?}", log.borrow());
        // No keyring slot: only the id.
        resync_ids(None, None, &both, &mut recorder(&log)).unwrap();
        assert_eq!(*log.borrow(), vec![format!("record {}", k(9).id())]);
    }

    #[test]
    fn resume_resyncs_first_key() {
        let mut io = world();
        for n in NAMES {
            let sealed = crypt::seal(n, format!("{n}=1\n").as_bytes(), &k(7)).unwrap();
            io.files.insert(n.into(), sealed);
        }
        io.slots = vec![k(9), k(7)];
        drive(&mut io, &mut |_| Ok(())).unwrap();
        assert_eq!(io.resynced, vec![k(9).id()]);
        all_open(&io, &[k(9)]);
        let mut fresh = world();
        drive(&mut fresh, &mut |_| Ok(())).unwrap();
        assert!(fresh.resynced.is_empty());
    }

    const NAMES: [&str; 3] = ["a", "b", "c"];

    fn world() -> MemIo {
        let mut io = MemIo {
            slots: vec![k(7)],
            ..MemIo::default()
        };
        for n in NAMES {
            let sealed = crypt::seal(n, format!("{n}=1\n").as_bytes(), &k(7)).unwrap();
            io.files.insert(n.into(), sealed);
        }
        io
    }

    fn all_open(io: &MemIo, keys: &[MasterKey]) {
        for n in NAMES {
            let (c, _) = crypt::open(n, &io.files[n], keys).unwrap();
            assert_eq!(&c[..], format!("{n}=1\n").as_bytes());
        }
    }

    fn st(keys: usize, on_old: &[&str], started: bool, verified: bool) -> State {
        State {
            keys,
            on_old: on_old.iter().map(|s| s.to_string()).collect(),
            started,
            verified,
        }
    }

    #[test]
    fn next_step_table() {
        assert_eq!(next_step(&st(1, &[], false, false)), Step::AddNew);
        assert_eq!(
            next_step(&st(2, &["x", "y"], true, false)),
            Step::Reencrypt("x".into())
        );
        assert_eq!(next_step(&st(2, &[], true, false)), Step::Verify);
        assert_eq!(next_step(&st(2, &[], true, true)), Step::DropOld);
        assert_eq!(next_step(&st(1, &[], true, true)), Step::Done);
    }

    #[test]
    fn full_run() {
        let mut io = world();
        let mut steps = vec![];
        let n = drive(&mut io, &mut |s| {
            steps.push(s.clone());
            Ok(())
        })
        .unwrap();
        assert_eq!(n, 3);
        assert_eq!(steps.len(), 6);
        assert_eq!(steps[0], Step::AddNew);
        assert_eq!(steps[4], Step::Verify);
        assert_eq!(steps[5], Step::DropOld);
        assert_eq!(io.slots.len(), 1);
        assert!(!io.slots[0].ct_eq(&k(7)));
        all_open(&io, &io.slots);
        assert!(crypt::open("a", &io.files["a"], &[k(7)]).is_err());
    }

    #[test]
    fn resume_after_each_step() {
        // 1 AddNew + 3 files + Verify + DropOld
        for fail_at in 1..=6 {
            let mut io = world();
            let mut calls = 0;
            let r = drive(&mut io, &mut |_| {
                calls += 1;
                if calls == fail_at {
                    Err(EeError::new(Exit::Error, "crash"))
                } else {
                    Ok(())
                }
            });
            assert!(r.is_err(), "fail_at {fail_at}");
            all_open(&io, &io.slots);
            drive(&mut io, &mut |_| Ok(())).unwrap();
            assert_eq!(io.slots.len(), 1, "fail_at {fail_at}");
            assert!(!io.slots[0].ct_eq(&k(7)), "fail_at {fail_at}");
            all_open(&io, &io.slots[..1]);
        }
    }

    #[test]
    fn old_never_dropped_on_verify_failure() {
        let mut io = world();
        io.bad_write = Some("b".into());
        let mut steps = vec![];
        let r = drive(&mut io, &mut |s| {
            steps.push(s.clone());
            Ok(())
        });
        assert!(r.is_err());
        assert!(!steps.contains(&Step::DropOld));
        assert_eq!(io.slots.len(), 2);
        assert!(io.slots[1].ct_eq(&k(7)));
    }

    #[test]
    fn unreadable_file_stops_before_any_change() {
        let mut io = world();
        io.files.insert("x".into(), b"junk".to_vec());
        assert!(drive(&mut io, &mut |_| Ok(())).is_err());
        assert_eq!(io.slots.len(), 1);
        assert!(io.slots[0].ct_eq(&k(7)));
    }
}
