//! The clone of the config repository, through the `git` program.

use crate::cmd::teach::git::{Output, Spec, run};
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(60);
const ASK: Duration = Duration::from_secs(12);
/// For what goes over the network: pictures on a slow line take a while.
const TRANSFER: Duration = Duration::from_secs(15 * 60);

pub struct Repo {
    pub dir: PathBuf,
}

fn spec(place: Vec<String>, args: &[&str]) -> Spec {
    let mut all = place;
    for setting in [
        "core.hooksPath=/dev/null",
        "core.autocrlf=false",
        "core.fileMode=true",
        // A link in the repository must not lead out of it.
        "core.symlinks=false",
        "commit.gpgSign=false",
        "protocol.ext.allow=never",
        // A line that went away, as after sleep, must not hold up the next try.
        "http.lowSpeedLimit=1",
        "http.lowSpeedTime=20",
    ] {
        all.extend(["-c".to_owned(), setting.to_owned()]);
    }
    if crate::cmd::common::have("gh") {
        all.extend([
            "-c".to_owned(),
            "credential.https://github.com.helper=!gh auth git-credential".to_owned(),
        ]);
    }
    all.extend(args.iter().map(|a| (*a).to_owned()));
    let mut env = vec![
        ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
        ("LC_ALL".to_owned(), "C".to_owned()),
    ];
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        env.push(("GIT_SSH_COMMAND".into(), "ssh -o BatchMode=yes".into()));
    }
    Spec {
        program: "git".into(),
        args: all,
        env,
        cwd: None,
    }
}

fn message(out: &Output) -> String {
    let text = if out.stderr.trim().is_empty() {
        &out.stdout
    } else {
        &out.stderr
    };
    text.trim().to_owned()
}

fn nul(text: &str) -> Vec<String> {
    text.split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Repo {
    /// Any exit code.
    pub fn try_git(&self, args: &[&str]) -> Result<Output> {
        let limit = match args[0] {
            "fetch" | "push" => TRANSFER,
            _ => TIMEOUT,
        };
        self.git_within(args, limit)
    }

    fn git_within(&self, args: &[&str], limit: Duration) -> Result<Output> {
        let dir = self.dir.display();
        // Named, so that variables of a git that runs us do not count.
        let place = vec![
            format!("--git-dir={dir}/.git"),
            format!("--work-tree={dir}"),
        ];
        let mut spec = spec(place, args);
        spec.cwd = Some(self.dir.clone());
        run(&spec, limit).map_err(anyhow::Error::msg)
    }

    pub fn git(&self, args: &[&str]) -> Result<String> {
        let out = self.try_git(args)?;
        if out.code != Some(0) {
            bail!("git {}: {}", args[0], message(&out));
        }
        Ok(out.stdout)
    }

    pub fn list(&self, args: &[&str]) -> Result<Vec<String>> {
        Ok(nul(&self.git(args)?))
    }

    pub fn clone(url: &str, dir: &Path) -> Result<Repo> {
        let to = dir.display().to_string();
        let out = run(
            &spec(
                Vec::new(),
                &["clone", "--no-recurse-submodules", "--", url, &to],
            ),
            TRANSFER,
        )
        .map_err(anyhow::Error::msg)?;
        if out.code != Some(0) {
            bail!("cannot clone {url}: {}", message(&out));
        }
        let repo = Repo {
            dir: dir.to_owned(),
        };
        if repo.head()?.is_none() {
            repo.git(&["symbolic-ref", "HEAD", "refs/heads/main"])?;
        }
        if repo.try_git(&["config", "user.email"])?.code != Some(0) {
            repo.git(&["config", "user.name", "magic"])?;
            repo.git(&["config", "user.email", "magic@localhost"])?;
        }
        Ok(repo)
    }

    fn commit_of(&self, name: &str) -> Result<Option<String>> {
        let name = format!("{name}^{{commit}}");
        let out = self.try_git(&["rev-parse", "--verify", "--quiet", &name])?;
        Ok((out.code == Some(0)).then(|| out.stdout.trim().to_owned()))
    }

    pub fn head(&self) -> Result<Option<String>> {
        self.commit_of("HEAD")
    }

    pub fn branch(&self) -> Result<String> {
        Ok(self
            .git(&["symbolic-ref", "--short", "HEAD"])?
            .trim()
            .to_owned())
    }

    /// The commit of the server, as of the last fetch.
    pub fn remote(&self) -> Result<Option<String>> {
        self.commit_of(&format!("refs/remotes/origin/{}", self.branch()?))
    }

    /// Asks the server for commits; what is wrong if it does not answer.
    pub fn fetch(&self) -> Result<Option<String>> {
        let branch = format!("refs/heads/{}", self.branch()?);
        // Quick to ask, also over a line that is only half there.
        let there = self.git_within(&["ls-remote", "origin", &branch], ASK);
        let there = match there {
            Ok(out) if out.code == Some(0) => out.stdout,
            Ok(out) => return Ok(Some(message(&out))),
            Err(e) => return Ok(Some(format!("{e:#}"))),
        };
        let known = self.remote()?;
        if known.is_some() && there.split_whitespace().next() == known.as_deref() {
            return Ok(None);
        }
        Ok(
            match self.try_git(&["fetch", "--quiet", "--prune", "--no-tags", "origin"]) {
                Ok(out) if out.code == Some(0) => None,
                Ok(out) => Some(message(&out)),
                Err(e) => Some(format!("{e:#}")),
            },
        )
    }

    pub fn url(&self) -> Result<String> {
        Ok(self
            .git(&["remote", "get-url", "origin"])?
            .trim()
            .to_owned())
    }

    pub fn has(&self, commit: &str, ancestor: &str) -> Result<bool> {
        let out = self.try_git(&["merge-base", "--is-ancestor", ancestor, commit])?;
        Ok(out.code == Some(0))
    }

    /// Everything in the working tree as a commit; false if nothing changed.
    pub fn commit(&self, text: impl Fn(&[String]) -> String) -> Result<bool> {
        self.git(&["add", "--all", "--force", "."])?;
        let changed = self.list(&["diff", "--cached", "--name-only", "--no-renames", "-z"])?;
        if changed.is_empty() {
            return Ok(false);
        }
        self.commit_staged(&text(&changed))?;
        Ok(true)
    }

    pub fn commit_staged(&self, text: &str) -> Result<()> {
        self.git(&["commit", "--quiet", "--message", text])?;
        Ok(())
    }

    /// Takes `path` as it is in `commit`, or removes it if it is not there.
    pub fn take(&self, commit: &str, path: &str) -> Result<()> {
        let there = self.try_git(&["cat-file", "-e", &format!("{commit}:{path}")])?;
        if there.code == Some(0) {
            self.git(&["checkout", commit, "--", path])?;
        } else {
            self.git(&["rm", "--quiet", "--force", "--ignore-unmatch", "--", path])?;
        }
        Ok(())
    }
}
