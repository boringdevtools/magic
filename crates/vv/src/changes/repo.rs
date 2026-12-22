//! Contract between the git layer (`git.rs`) and the TUI (`app.rs`).

/// Result type: the error is a short, user-facing message (git's last stderr line).
pub type Res<T> = Result<T, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Modified,
    Added,
    Deleted,
    Renamed { from: String },
    TypeChange,
    Untracked,
    Conflicted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Path relative to the repo root.
    pub path: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Rebase,
    Merge,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// `None` = detached HEAD.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub changes: Vec<Change>,
    pub op: Option<Op>,
    /// HEAD commit id; `None` without a commit.
    pub oid: Option<String>,
    /// Paths with an index change.
    pub staged: Vec<String>,
    /// Paths with an index change and an unstaged one.
    pub partial: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blame {
    pub author: String,
    pub age_secs: u64,
    pub subject: String,
    /// `false` = the line is not in any commit yet.
    pub committed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Push {
    Pushed,
    /// Remote has commits we lack: sync first.
    Rejected,
    /// No remote configured: committed only.
    NoRemote,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sync {
    Clean,
    /// Paths with conflicts; from a rebase/merge, or (no op) an autostash pop.
    Conflicts(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The local changes/commits.
    Mine,
    /// The upstream side.
    Remote,
}

pub trait Repo {
    fn status(&self) -> Res<Status>;
    /// Unified diff vs HEAD; untracked = all added; binary = one line.
    fn diff(&self, c: &Change) -> Res<String>;
    /// Tracked: restore index + worktree from HEAD (added file: removed). Untracked: delete.
    fn discard(&self, c: &Change) -> Res<()>;
    /// `reset --hard HEAD` + `clean -fd` (ignored files stay).
    fn discard_all(&self) -> Res<()>;
    fn fetch(&self) -> Res<()>;
    /// Add the path (both sides of a rename) to the index; refuses conflicts.
    fn stage(&self, c: &Change) -> Res<()>;
    /// Take the path (and a rename's origin) out of the index; worktree kept.
    fn unstage(&self, c: &Change) -> Res<()>;
    /// Last 200 commits, one per line: hash, age, author, subject. Empty without commits.
    fn log(&self) -> Res<String>;
    /// Content of `HEAD:path`; `None` if not a file there.
    fn head_text(&self, path: &str) -> Res<Option<String>>;
    /// Blame of the 1-based `line` of `contents`, as the unsaved text of `path`.
    fn blame(&self, path: &str, line: usize, contents: &str) -> Res<Blame>;
    /// Commit the staged set (nothing staged: `add -A` first), then push (`-u origin <branch>` without upstream).
    fn commit_push(&self, msg: &str) -> Res<Push>;
    /// Push existing commits (after a sync).
    fn push(&self) -> Res<Push>;
    /// `pull --rebase --autostash`.
    fn sync(&self) -> Res<Sync>;
    /// Take one side for a conflicted path and stage it.
    fn resolve(&self, path: &str, side: Side) -> Res<()>;
    /// Stage a path resolved by hand (refuses while conflict markers remain).
    fn mark_resolved(&self, path: &str) -> Res<()>;
    /// `rebase --continue` / merge commit; may stop on the next conflict.
    fn continue_op(&self) -> Res<Sync>;
    fn abort_op(&self) -> Res<()>;
}
