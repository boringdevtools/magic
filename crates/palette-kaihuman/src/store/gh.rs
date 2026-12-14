//! GitHub backend: default branch only, as the console. One file = contents PUT/DELETE with
//! its sha; anything else = one git-data commit on the head it checked ([`Client::commit_files`]).

use std::collections::BTreeMap;

use super::{Change, Commit, Entry, File, Store, base_holds, check_changes};
use crate::error::KhError;
use crate::gh::client::{Client, FileChange};

pub struct GhStore {
    client: Client,
}

impl GhStore {
    pub fn new(client: Client) -> Self {
        GhStore { client }
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    fn current_sha(&self, path: &str) -> Result<Option<String>, KhError> {
        Ok(self.client.read_bytes(path)?.map(|(_, sha)| sha))
    }

    fn single(&self, c: &Change, message: &str) -> Result<Commit, KhError> {
        let absent = matches!(c.base, super::Base::Absent);
        let base = match &c.base {
            super::Base::Any => self.current_sha(&c.path)?,
            super::Base::Absent => None,
            super::Base::Sha(s) => Some(s.clone()),
        };
        let commit = match (&c.bytes, base) {
            (Some(bytes), base) => {
                match self
                    .client
                    .put_bytes(&c.path, bytes, base.as_deref(), message)
                {
                    // 409 / 422 on a create-only write: the file is there.
                    Err(KhError::Conflict(_)) if absent => {
                        return Err(KhError::Conflict(format!("{} already exists", c.path)));
                    }
                    r => r?,
                }
            }
            (None, Some(sha)) => self.client.delete_file(&c.path, &sha, message)?,
            (None, None) => return Ok(Commit::default()),
        };
        Ok(Commit {
            sha: Some(commit),
            paths: vec![c.path.clone()],
        })
    }
}

impl Store for GhStore {
    fn kind(&self) -> &'static str {
        "github"
    }

    fn name(&self) -> String {
        self.client.repo().to_string()
    }

    fn tree(&self) -> Result<Vec<Entry>, KhError> {
        let mut out: Vec<Entry> = self
            .client
            .tree_at("HEAD")?
            .into_iter()
            .filter(|e| e.kind == "blob")
            .map(|e| Entry {
                path: e.path,
                sha: e.sha,
                size: e.size.unwrap_or(0),
            })
            .collect();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    fn read(&self, path: &str) -> Result<Option<File>, KhError> {
        super::check_path(path).map_err(|_| KhError::Usage(format!("bad path {path:?}")))?;
        Ok(self
            .client
            .read_bytes(path)?
            .map(|(bytes, sha)| File { bytes, sha }))
    }

    fn commit(&self, changes: &[Change], message: &str) -> Result<Commit, KhError> {
        check_changes(changes)?;
        match changes {
            [] => return Ok(Commit::default()),
            [one] => return self.single(one, message),
            _ => {}
        }
        let head = self.client.head()?;
        let now: BTreeMap<String, String> = self
            .client
            .tree_at(&head.tree)?
            .into_iter()
            .filter(|e| e.kind == "blob")
            .map(|e| (e.path, e.sha))
            .collect();
        let mut batch = Vec::with_capacity(changes.len());
        for c in changes {
            let cur = now.get(&c.path).map(String::as_str);
            if !base_holds(&c.base, cur) {
                return Err(KhError::Conflict(format!(
                    "{} changed since it was read",
                    c.path
                )));
            }
            // Deleting a missing file is a no-op (GitHub refuses a null sha for it).
            if c.bytes.is_none() && cur.is_none() {
                continue;
            }
            batch.push(FileChange {
                path: c.path.clone(),
                bytes: c.bytes.clone(),
            });
        }
        if batch.is_empty() {
            return Ok(Commit::default());
        }
        let sha = self.client.commit_files(&batch, message, &head)?;
        Ok(Commit {
            sha: Some(sha),
            paths: batch.into_iter().map(|c| c.path).collect(),
        })
    }
}
