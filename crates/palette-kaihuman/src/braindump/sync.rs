//! Braindump sync with GitHub: push what changed here, then pull what changed there. Port of REF
//! `braindumps.rs` (`sync`, `push`, `resolve`, `delete`, `pull`; async → blocking). Every
//! braindump is tried; the answer is the first failure, retried on the next sync.

use std::sync::Mutex;

use super::reconcile::{
    DeleteRefused, Pull, Push, Refused, delete_refused_step, pull_step, push_step, refused_step,
};
use super::store::{Store, Synced, is_braindump_id, repo_path, title};
use crate::formats::braindumps::BRAINDUMP_FOLDER;
use crate::gh::client::{Client, Delete, Put, Read};

/// The GitHub calls a sync makes, so the rules are testable without GitHub.
pub trait Remote {
    /// The file's text and version, or `None` when it does not exist.
    fn read(&self, path: &str) -> Result<Option<Synced>, String>;
    fn put(&self, path: &str, text: &str, sha: Option<&str>, message: &str) -> Result<Put, String>;
    fn delete(&self, path: &str, sha: &str, message: &str) -> Result<Delete, String>;
    /// `(id, sha)` of each braindump in the repo.
    fn list(&self) -> Result<Vec<(String, String)>, String>;
}

impl Remote for Client {
    fn read(&self, path: &str) -> Result<Option<Synced>, String> {
        Ok(match Client::read(self, path, None)? {
            Read::Found { content, sha, .. } => Some(Synced { sha, text: content }),
            Read::Missing | Read::NotModified => None,
        })
    }

    fn put(&self, path: &str, text: &str, sha: Option<&str>, message: &str) -> Result<Put, String> {
        Client::put(self, path, text, sha, message)
    }

    fn delete(&self, path: &str, sha: &str, message: &str) -> Result<Delete, String> {
        Client::delete(self, path, sha, message)
    }

    fn list(&self) -> Result<Vec<(String, String)>, String> {
        Ok(self
            .folder(BRAINDUMP_FOLDER)?
            .into_iter()
            .filter(|e| e.kind == "file")
            .filter_map(|e| {
                let id = e.name.strip_suffix(".md")?;
                is_braindump_id(id).then(|| (id.to_string(), e.sha))
            })
            .collect())
    }
}

/// Only one sync at a time (editor timers, `d` deletes, `tick`).
static SYNCING: Mutex<()> = Mutex::new(());

const RETRY: &str = "changed while syncing: will retry";

pub fn sync(store: &Store, remote: &impl Remote, now_ms: u64) -> Result<(), String> {
    let _syncing = SYNCING.lock().unwrap_or_else(|p| p.into_inner());
    let mut first = None;
    for id in store.ids() {
        if let Err(e) = push(store, remote, &id, now_ms) {
            first.get_or_insert(e);
        }
    }
    if let Err(e) = pull(store, remote) {
        first.get_or_insert(e);
    }
    first.map_or(Ok(()), Err)
}

fn push(store: &Store, remote: &impl Remote, id: &str, now_ms: u64) -> Result<(), String> {
    let path = repo_path(id);
    let (text, synced) = store.snapshot(id);
    match push_step(text, synced) {
        Push::Nothing => Ok(()),
        Push::Delete(synced) => delete(store, remote, id, &path, &synced),
        Push::Write { text, synced } => {
            let message = format!("braindump: {}", title(&text));
            let sha = synced.as_ref().map(|s| s.sha.as_str());
            if let Put::Written { sha } = remote.put(&path, &text, sha, &message)? {
                return store.record(id, &Synced { sha, text });
            }
            resolve(store, remote, id, &path, text, synced, &message, now_ms)
        }
    }
}

/// GitHub refused the write: the file is not the version this machine last saw.
#[allow(clippy::too_many_arguments)]
fn resolve(
    store: &Store,
    remote: &impl Remote,
    id: &str,
    path: &str,
    text: String,
    synced: Option<Synced>,
    message: &str,
    now_ms: u64,
) -> Result<(), String> {
    let theirs = remote.read(path)?;
    match refused_step(&text, synced.as_ref(), theirs.as_ref()) {
        Refused::Recreate => {
            return match remote.put(path, &text, None, message)? {
                Put::Written { sha } => store.record(id, &Synced { sha, text }),
                Put::Rejected => Err(format!("{path} {RETRY}")),
            };
        }
        Refused::Record => return store.record(id, theirs.as_ref().expect("theirs")),
        Refused::Overwrite => {}
        Refused::KeepBoth => {
            let theirs = theirs.as_ref().expect("theirs");
            // Their version becomes a braindump of its own, and this one is based on theirs from
            // now on, so a failure below never makes a second copy.
            let copy = store.save(None, &theirs.text, now_ms)?;
            store.record(id, theirs)?;
            if let Some(copy) = copy {
                let message = format!("braindump: {} (other version)", title(&theirs.text));
                if let Put::Written { sha } =
                    remote.put(&repo_path(&copy), &theirs.text, None, &message)?
                {
                    store.record(
                        &copy,
                        &Synced {
                            sha,
                            text: theirs.text.clone(),
                        },
                    )?;
                }
            }
        }
    }
    let theirs_sha = theirs.map(|t| t.sha).unwrap_or_default();
    match remote.put(path, &text, Some(&theirs_sha), message)? {
        Put::Written { sha } => store.record(id, &Synced { sha, text }),
        Put::Rejected => Err(format!("{path} {RETRY}")),
    }
}

fn delete(
    store: &Store,
    remote: &impl Remote,
    id: &str,
    path: &str,
    synced: &Synced,
) -> Result<(), String> {
    let message = format!("braindump: delete {}", title(&synced.text));
    match remote.delete(path, &synced.sha, &message)? {
        Delete::Deleted | Delete::Missing => return store.forget(id),
        Delete::Rejected => {}
    }
    let theirs = remote.read(path)?;
    match delete_refused_step(synced, theirs.as_ref()) {
        DeleteRefused::Forget => store.forget(id),
        DeleteRefused::RetryWith(sha) => match remote.delete(path, &sha, &message)? {
            Delete::Deleted | Delete::Missing => store.forget(id),
            Delete::Rejected => Err(format!("{path} {RETRY}")),
        },
        DeleteRefused::Take => store.take(id, None, theirs.expect("theirs")),
    }
}

/// Takes new and changed braindumps from GitHub and drops the ones deleted there, only where
/// nothing here is waiting to be sent.
fn pull(store: &Store, remote: &impl Remote) -> Result<(), String> {
    let theirs = remote.list()?;
    for (id, sha) in &theirs {
        let (text, synced) = store.snapshot(id);
        let Pull::Take { expected } = pull_step(text.as_deref(), synced.as_ref(), sha) else {
            continue;
        };
        if let Some(file) = remote.read(&repo_path(id))? {
            store.take(id, expected.as_deref(), file)?;
        }
    }
    for id in store.ids() {
        if theirs.iter().any(|(known, _)| *known == id) {
            continue;
        }
        if let (_, Some(synced)) = store.snapshot(&id) {
            store.drop_if_unchanged(&id, &synced)?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// GitHub in memory: path → (sha, text), a version counter, an offline switch.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub files: RefCell<BTreeMap<String, Synced>>,
        next: RefCell<u32>,
        pub offline: RefCell<bool>,
        /// When set, writes fail as if offline once this many have been made.
        pub puts_left: RefCell<Option<u32>>,
        pub messages: RefCell<Vec<String>>,
    }

    impl Fake {
        fn online(&self) -> Result<(), String> {
            if *self.offline.borrow() {
                return Err("Could not reach GitHub: offline".into());
            }
            Ok(())
        }

        fn version(&self) -> String {
            *self.next.borrow_mut() += 1;
            format!("v{}", self.next.borrow())
        }

        /// A change made elsewhere.
        pub fn edit(&self, id: &str, text: &str) {
            let sha = self.version();
            self.files.borrow_mut().insert(
                repo_path(id),
                Synced {
                    sha,
                    text: text.into(),
                },
            );
        }

        pub fn text(&self, id: &str) -> Option<String> {
            self.files
                .borrow()
                .get(&repo_path(id))
                .map(|f| f.text.clone())
        }

        pub fn texts(&self) -> Vec<String> {
            let mut t: Vec<String> = self
                .files
                .borrow()
                .values()
                .map(|f| f.text.clone())
                .collect();
            t.sort();
            t
        }
    }

    impl Remote for Fake {
        fn read(&self, path: &str) -> Result<Option<Synced>, String> {
            self.online()?;
            Ok(self.files.borrow().get(path).cloned())
        }

        fn put(
            &self,
            path: &str,
            text: &str,
            sha: Option<&str>,
            message: &str,
        ) -> Result<Put, String> {
            self.online()?;
            if let Some(left) = self.puts_left.borrow_mut().as_mut() {
                if *left == 0 {
                    return Err("Could not reach GitHub: offline".into());
                }
                *left -= 1;
            }
            let current = self.files.borrow().get(path).map(|f| f.sha.clone());
            if current.as_deref() != sha {
                return Ok(Put::Rejected);
            }
            let sha = self.version();
            self.files.borrow_mut().insert(
                path.into(),
                Synced {
                    sha: sha.clone(),
                    text: text.into(),
                },
            );
            self.messages.borrow_mut().push(message.into());
            Ok(Put::Written { sha })
        }

        fn delete(&self, path: &str, sha: &str, message: &str) -> Result<Delete, String> {
            self.online()?;
            let mut files = self.files.borrow_mut();
            match files.get(path) {
                None => Ok(Delete::Missing),
                Some(f) if f.sha != sha => Ok(Delete::Rejected),
                Some(_) => {
                    files.remove(path);
                    self.messages.borrow_mut().push(message.into());
                    Ok(Delete::Deleted)
                }
            }
        }

        fn list(&self) -> Result<Vec<(String, String)>, String> {
            self.online()?;
            Ok(self
                .files
                .borrow()
                .iter()
                .filter_map(|(path, f)| {
                    let id = path.strip_prefix(".kh/braindumps/")?.strip_suffix(".md")?;
                    Some((id.to_string(), f.sha.clone()))
                })
                .collect())
        }
    }

    fn store() -> (tempfile::TempDir, Store) {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path(), "o/r").unwrap();
        (t, s)
    }

    fn texts(store: &Store) -> Vec<(String, bool)> {
        let mut t: Vec<(String, bool)> = store
            .list()
            .into_iter()
            .map(|d| (d.text, d.synced))
            .collect();
        t.sort();
        t
    }

    fn ok(store: &Store, fake: &Fake) {
        sync(store, fake, 5_000).unwrap();
    }

    #[test]
    fn creates_then_updates_with_the_version_it_got_back() {
        let (_t, store) = store();
        let fake = Fake::default();
        let id = store.save(None, "# Plan\n- a", 1_000).unwrap().unwrap();
        assert_eq!(texts(&store), [("# Plan\n- a".into(), false)]);
        ok(&store, &fake);
        assert_eq!(fake.text(&id).as_deref(), Some("# Plan\n- a"));
        assert_eq!(texts(&store), [("# Plan\n- a".into(), true)]);
        store.save(Some(&id), "# Plan\n- a\n- b", 0).unwrap();
        ok(&store, &fake);
        assert_eq!(fake.text(&id).as_deref(), Some("# Plan\n- a\n- b"));
        assert_eq!(
            *fake.messages.borrow(),
            ["braindump: Plan", "braindump: Plan"]
        );
        ok(&store, &fake);
        assert_eq!(
            fake.messages.borrow().len(),
            2,
            "nothing changed: nothing written"
        );
    }

    #[test]
    fn never_creates_an_empty_one_and_deletes_a_cleared_one() {
        let (_t, store) = store();
        let fake = Fake::default();
        assert_eq!(store.save(None, "", 1).unwrap(), None);
        let id = store.save(None, "x", 1).unwrap().unwrap();
        ok(&store, &fake);
        assert_eq!(store.save(Some(&id), "", 2).unwrap(), None);
        assert!(store.list().is_empty());
        ok(&store, &fake);
        assert!(fake.texts().is_empty());
        assert!(store.ids().is_empty(), "the sync record goes too");
    }

    #[test]
    fn keeps_everything_while_offline_and_sends_it_later() {
        let (_t, store) = store();
        let fake = Fake::default();
        *fake.offline.borrow_mut() = true;
        let id = store.save(None, "typed on the train", 1).unwrap().unwrap();
        let e = sync(&store, &fake, 5).unwrap_err();
        assert!(e.contains("offline"), "{e}");
        assert_eq!(texts(&store), [("typed on the train".into(), false)]);
        *fake.offline.borrow_mut() = false;
        ok(&store, &fake);
        assert_eq!(fake.text(&id).as_deref(), Some("typed on the train"));
    }

    #[test]
    fn retries_with_the_new_version_when_only_the_version_is_stale() {
        let (_t, store) = store();
        let fake = Fake::default();
        let id = store.save(None, "one", 1).unwrap().unwrap();
        ok(&store, &fake);
        fake.edit(&id, "one");
        store.save(Some(&id), "one, two", 0).unwrap();
        ok(&store, &fake);
        assert_eq!(fake.texts(), ["one, two"]);
        assert_eq!(texts(&store), [("one, two".into(), true)]);
    }

    #[test]
    fn keeps_both_versions_when_edited_in_two_places() {
        let (_t, store) = store();
        let fake = Fake::default();
        let id = store.save(None, "base", 1).unwrap().unwrap();
        ok(&store, &fake);
        fake.edit(&id, "theirs");
        store.save(Some(&id), "mine", 0).unwrap();
        ok(&store, &fake);
        assert_eq!(fake.text(&id).as_deref(), Some("mine"));
        assert_eq!(fake.texts(), ["mine", "theirs"]);
        assert_eq!(
            texts(&store),
            [("mine".into(), true), ("theirs".into(), true)]
        );
    }

    #[test]
    fn makes_only_one_copy_when_the_conflict_takes_two_syncs() {
        let (_t, store) = store();
        let fake = Fake::default();
        let id = store.save(None, "base", 1).unwrap().unwrap();
        ok(&store, &fake);
        fake.edit(&id, "theirs");
        store.save(Some(&id), "mine", 0).unwrap();
        *fake.puts_left.borrow_mut() = Some(2);
        assert!(sync(&store, &fake, 5_000).is_err());
        assert_eq!(fake.text(&id).as_deref(), Some("theirs"));
        *fake.puts_left.borrow_mut() = None;
        ok(&store, &fake);
        assert_eq!(fake.texts(), ["mine", "theirs"]);
        assert_eq!(
            texts(&store),
            [("mine".into(), true), ("theirs".into(), true)]
        );
    }

    #[test]
    fn sends_again_what_was_typed_after_a_delete_elsewhere() {
        let (_t, store) = store();
        let fake = Fake::default();
        let id = store.save(None, "draft", 1).unwrap().unwrap();
        ok(&store, &fake);
        fake.files.borrow_mut().clear();
        store.save(Some(&id), "draft, more", 0).unwrap();
        ok(&store, &fake);
        assert_eq!(fake.text(&id).as_deref(), Some("draft, more"));
    }

    #[test]
    fn drops_what_was_deleted_elsewhere_and_not_touched_here() {
        let (_t, store) = store();
        let fake = Fake::default();
        store.save(None, "done with this", 1).unwrap();
        ok(&store, &fake);
        fake.files.borrow_mut().clear();
        ok(&store, &fake);
        assert!(store.list().is_empty());
        assert!(store.ids().is_empty());
    }

    #[test]
    fn takes_new_and_changed_braindumps_from_github() {
        let (_t, store) = store();
        let fake = Fake::default();
        let id = store.save(None, "mine", 1).unwrap().unwrap();
        ok(&store, &fake);
        fake.edit(&id, "mine, edited elsewhere");
        fake.edit("42", "from the other laptop");
        ok(&store, &fake);
        assert_eq!(
            texts(&store),
            [
                ("from the other laptop".into(), true),
                ("mine, edited elsewhere".into(), true)
            ]
        );
    }

    #[test]
    fn a_delete_here_never_throws_away_an_edit_made_elsewhere() {
        let (_t, store) = store();
        let fake = Fake::default();
        let id = store.save(None, "old", 1).unwrap().unwrap();
        ok(&store, &fake);
        fake.edit(&id, "new, from elsewhere");
        store.save(Some(&id), "", 0).unwrap();
        ok(&store, &fake);
        assert_eq!(fake.text(&id).as_deref(), Some("new, from elsewhere"));
        assert_eq!(texts(&store), [("new, from elsewhere".into(), true)]);
    }

    #[test]
    fn deletes_only_the_last_seen_version_and_retries_a_stale_one() {
        let (_t, store) = store();
        let fake = Fake::default();
        let id = store.save(None, "old", 1).unwrap().unwrap();
        ok(&store, &fake);
        fake.edit(&id, "old");
        store.save(Some(&id), "", 0).unwrap();
        ok(&store, &fake);
        assert!(fake.texts().is_empty());
        assert!(store.ids().is_empty());
    }
}
