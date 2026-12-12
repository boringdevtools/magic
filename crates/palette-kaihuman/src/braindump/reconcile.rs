//! The reconciliation table, pure (REF `braindumps.rs` `push` / `resolve` / `delete` / `pull`).
//!
//! | `<id>.md` | `<id>.json`   | state                             |
//! | --------- | ------------- | --------------------------------- |
//! | yes       | no            | new here: create it on GitHub     |
//! | yes       | other text    | edited here: update it on GitHub  |
//! | yes       | same text     | synced                            |
//! | no        | yes           | deleted here: delete it on GitHub |

use super::store::Synced;

/// What a push does for one id.
#[derive(Debug, PartialEq)]
pub enum Push {
    Nothing,
    /// Deleted here: delete the version last seen.
    Delete(Synced),
    /// New or edited here: write `text` over `synced` (or create).
    Write {
        text: String,
        synced: Option<Synced>,
    },
}

pub fn push_step(text: Option<String>, synced: Option<Synced>) -> Push {
    match (text, synced) {
        (None, None) => Push::Nothing,
        (Some(t), Some(s)) if t == s.text => Push::Nothing,
        (None, Some(s)) => Push::Delete(s),
        (Some(text), synced) => Push::Write { text, synced },
    }
}

/// GitHub refused a write; what its current version means.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// Gone there: create it again with what was typed here.
    Recreate,
    /// Same text there: only record their version.
    Record,
    /// Only the version was stale (their text is the one last seen here): overwrite theirs.
    Overwrite,
    /// Edited in two places: keep theirs as a new braindump, then overwrite.
    KeepBoth,
}

pub fn refused_step(mine: &str, synced: Option<&Synced>, theirs: Option<&Synced>) -> Refused {
    match theirs {
        None => Refused::Recreate,
        Some(t) if t.text == mine => Refused::Record,
        Some(t) if synced.is_some_and(|s| s.text == t.text) => Refused::Overwrite,
        Some(_) => Refused::KeepBoth,
    }
}

/// A delete was refused (stale version); what their current version means.
#[derive(Debug, PartialEq)]
pub enum DeleteRefused {
    /// Gone there too.
    Forget,
    /// Same text, new version: delete that version.
    RetryWith(String),
    /// Edited elsewhere after it was last seen here: a delete never throws that away.
    Take,
}

pub fn delete_refused_step(synced: &Synced, theirs: Option<&Synced>) -> DeleteRefused {
    match theirs {
        None => DeleteRefused::Forget,
        Some(t) if t.text == synced.text => DeleteRefused::RetryWith(t.sha.clone()),
        Some(_) => DeleteRefused::Take,
    }
}

/// What a pull does for one id GitHub lists with `sha`.
#[derive(Debug, PartialEq)]
pub enum Pull {
    Skip,
    /// Read theirs and take it unless the text here is no longer `expected`.
    Take {
        expected: Option<String>,
    },
}

pub fn pull_step(text: Option<&str>, synced: Option<&Synced>, sha: &str) -> Pull {
    match (text, synced) {
        (_, Some(s)) if s.sha == sha => Pull::Skip,
        (None, None) => Pull::Take { expected: None },
        (Some(t), Some(s)) if t == s.text => Pull::Take {
            expected: Some(t.to_string()),
        },
        // Edited, created or deleted here: the next push settles it.
        _ => Pull::Skip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(sha: &str, text: &str) -> Synced {
        Synced {
            sha: sha.into(),
            text: text.into(),
        }
    }

    #[test]
    fn push_table() {
        assert_eq!(push_step(None, None), Push::Nothing);
        assert_eq!(
            push_step(Some("a".into()), Some(s("v", "a"))),
            Push::Nothing
        );
        assert_eq!(
            push_step(None, Some(s("v", "a"))),
            Push::Delete(s("v", "a"))
        );
        assert_eq!(
            push_step(Some("a".into()), None),
            Push::Write {
                text: "a".into(),
                synced: None
            }
        );
        assert_eq!(
            push_step(Some("b".into()), Some(s("v", "a"))),
            Push::Write {
                text: "b".into(),
                synced: Some(s("v", "a"))
            }
        );
    }

    #[test]
    fn refused_write_table() {
        let base = s("v1", "base");
        assert_eq!(refused_step("mine", Some(&base), None), Refused::Recreate);
        assert_eq!(
            refused_step("mine", Some(&base), Some(&s("v2", "mine"))),
            Refused::Record
        );
        assert_eq!(
            refused_step("mine", Some(&base), Some(&s("v2", "base"))),
            Refused::Overwrite
        );
        assert_eq!(
            refused_step("mine", Some(&base), Some(&s("v2", "theirs"))),
            Refused::KeepBoth
        );
        assert_eq!(
            refused_step("mine", None, Some(&s("v2", "theirs"))),
            Refused::KeepBoth
        );
    }

    #[test]
    fn refused_delete_table() {
        let seen = s("v1", "old");
        assert_eq!(delete_refused_step(&seen, None), DeleteRefused::Forget);
        assert_eq!(
            delete_refused_step(&seen, Some(&s("v2", "old"))),
            DeleteRefused::RetryWith("v2".into())
        );
        assert_eq!(
            delete_refused_step(&seen, Some(&s("v2", "new"))),
            DeleteRefused::Take
        );
    }

    #[test]
    fn pull_table() {
        let seen = s("v1", "a");
        assert_eq!(pull_step(Some("a"), Some(&seen), "v1"), Pull::Skip);
        assert_eq!(pull_step(None, Some(&seen), "v1"), Pull::Skip);
        assert_eq!(pull_step(None, None, "v2"), Pull::Take { expected: None });
        assert_eq!(
            pull_step(Some("a"), Some(&seen), "v2"),
            Pull::Take {
                expected: Some("a".into())
            }
        );
        // Edited here, deleted here, or new here with the same id: left to the push.
        assert_eq!(pull_step(Some("b"), Some(&seen), "v2"), Pull::Skip);
        assert_eq!(pull_step(None, Some(&seen), "v2"), Pull::Skip);
        assert_eq!(pull_step(Some("x"), None, "v2"), Pull::Skip);
    }
}
