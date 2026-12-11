//! Project overlay trust (teach-2-eval.md 2.1 Q7): pure `Store` of path + sha256, project lookup,
//! tty prompt.

use std::fs;
use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::paths::Paths;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trusted {
    pub path: PathBuf,
    pub sha256: String,
}

/// `trust.toml`: `schema = 1`, `[[trusted]] path, sha256`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Store {
    pub trusted: Vec<Trusted>,
}

#[derive(Serialize, Deserialize)]
struct Raw {
    schema: u32,
    #[serde(default)]
    trusted: Vec<Trusted>,
}

impl Store {
    pub fn parse(text: &str) -> Result<Store> {
        let raw: Raw = toml::from_str(text).context("trust.toml")?;
        if raw.schema != 1 {
            bail!("trust.toml: unsupported schema {} (expected 1)", raw.schema);
        }
        Ok(Store {
            trusted: raw.trusted,
        })
    }

    pub fn to_toml(&self) -> String {
        let raw = Raw {
            schema: 1,
            trusted: self.trusted.clone(),
        };
        toml::to_string(&raw).unwrap_or_default()
    }

    /// Trust `(path, sha256)`; any older entry for the same path is replaced.
    pub fn add(&mut self, path: &Path, sha256: &str) {
        self.revoke(path);
        self.trusted.push(Trusted {
            path: path.to_path_buf(),
            sha256: sha256.to_string(),
        });
    }

    /// Remove every entry for `path`; true when something was removed.
    pub fn revoke(&mut self, path: &Path) -> bool {
        let n = self.trusted.len();
        self.trusted.retain(|t| t.path != path);
        self.trusted.len() != n
    }

    pub fn is_trusted(&self, path: &Path, sha256: &str) -> bool {
        self.trusted
            .iter()
            .any(|t| t.path == path && t.sha256 == sha256)
    }

    /// Missing file = empty store.
    pub fn load(paths: &Paths) -> Result<Store> {
        let f = store_path(paths);
        match fs::read_to_string(&f) {
            Ok(t) => Store::parse(&t).with_context(|| f.display().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
            Err(e) => Err(e).with_context(|| f.display().to_string()),
        }
    }

    /// Atomic write: tempfile in the same dir, then persist.
    pub fn save(&self, paths: &Paths) -> Result<()> {
        let f = store_path(paths);
        let dir = f.parent().context("trust.toml has no parent")?;
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(self.to_toml().as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(&f).map_err(|e| e.error)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectOverlay {
    Absent,
    Untrusted(PathBuf),
    Trusted(PathBuf, String),
}

pub fn store_path(paths: &Paths) -> PathBuf {
    paths.state.join("teach").join("trust.toml")
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Walk up from `cwd`: first dir where `marker(dir)` is an existing path; stop after the dir
/// holding `.git` (file or dir). `exists` is injected for tests.
pub fn find_root(
    cwd: &Path,
    marker: impl Fn(&Path) -> PathBuf,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    for dir in cwd.ancestors() {
        if exists(&marker(dir)) {
            return Some(dir.to_path_buf());
        }
        if exists(&dir.join(".git")) {
            return None;
        }
    }
    None
}

fn teach_dir(dir: &Path) -> PathBuf {
    dir.join(".magic").join("teach")
}

/// Walk up from `cwd`: first dir holding `.magic/teach/<tool>.toml`; stop after the dir with `.git`.
pub fn project_overlay(cwd: &Path, tool: &str, paths: &Paths) -> Result<ProjectOverlay> {
    let file = format!("{tool}.toml");
    let Some(root) = find_root(cwd, |d| teach_dir(d).join(&file), |p| p.exists()) else {
        return Ok(ProjectOverlay::Absent);
    };
    let path = teach_dir(&root).join(&file);
    let path = path.canonicalize().unwrap_or(path);
    let bytes = fs::read(&path).with_context(|| path.display().to_string())?;
    let sha = sha256_hex(&bytes);
    if Store::load(paths)?.is_trusted(&path, &sha) {
        let text =
            String::from_utf8(bytes).with_context(|| format!("{}: not UTF-8", path.display()))?;
        Ok(ProjectOverlay::Trusted(path, text))
    } else {
        Ok(ProjectOverlay::Untrusted(path))
    }
}

/// `teach trust [--revoke]`; tty only.
pub fn run(revoke: bool, paths: &Paths) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        bail!(
            "magic teach trust needs a terminal: a human must run `magic teach trust` in a terminal"
        );
    }
    let tty = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .context("cannot open /dev/tty: a human must run `magic teach trust` in a terminal")?;
    let mut input = BufReader::new(tty.try_clone()?);
    let mut out = tty;
    let cwd = std::env::current_dir()?;
    let Some(root) = find_root(&cwd, teach_dir, |p| p.exists()) else {
        bail!("no .magic/teach/ directory found from {}", cwd.display());
    };
    let mut files: Vec<PathBuf> = fs::read_dir(teach_dir(&root))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "toml") && p.is_file())
        .collect();
    files.sort();
    let mut store = Store::load(paths)?;
    let mut changed = false;
    for f in files {
        let path = f.canonicalize().unwrap_or(f);
        let bytes = fs::read(&path)?;
        let sha = sha256_hex(&bytes);
        eprintln!(
            "{}\nsha256 {sha}\n{}",
            path.display(),
            String::from_utf8_lossy(&bytes)
        );
        let verb = if revoke { "Revoke trust for" } else { "Trust" };
        write!(out, "{verb} {}? [y/N] ", path.display())?;
        out.flush()?;
        let mut ans = String::new();
        input.read_line(&mut ans)?;
        if !matches!(ans.trim(), "y" | "Y" | "yes") {
            continue;
        }
        if revoke {
            changed |= store.revoke(&path);
        } else {
            store.add(&path, &sha);
            changed = true;
        }
    }
    if changed {
        store.save(paths)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(root: &Path) -> Paths {
        Paths {
            config: root.join("config"),
            data: root.join("data"),
            state: root.join("state"),
            cache: root.join("cache"),
        }
    }

    #[test]
    fn store_round_trip() {
        let mut s = Store::default();
        s.add(Path::new("/a/x.toml"), "aa");
        s.add(Path::new("/b/y.toml"), "bb");
        let t = s.to_toml();
        assert!(t.contains("schema = 1"));
        assert_eq!(Store::parse(&t).unwrap(), s);
    }

    #[test]
    fn schema_must_be_one() {
        assert!(Store::parse("schema = 2\n").is_err());
        assert!(Store::parse("[[trusted]]\npath='/a'\nsha256='x'\n").is_err());
        assert!(Store::parse("schema = 1\n").unwrap().trusted.is_empty());
    }

    #[test]
    fn add_revoke_lookup() {
        let mut s = Store::default();
        let p = Path::new("/a/x.toml");
        s.add(p, "aa");
        assert!(s.is_trusted(p, "aa"));
        assert!(!s.is_trusted(p, "ab"));
        s.add(p, "ab");
        assert_eq!(s.trusted.len(), 1);
        assert!(s.is_trusted(p, "ab") && !s.is_trusted(p, "aa"));
        assert!(s.revoke(p));
        assert!(!s.revoke(p));
        assert!(!s.is_trusted(p, "ab"));
    }

    fn project(root: &Path, tool: &str, body: &str) -> PathBuf {
        let d = root.join("repo/.magic/teach");
        fs::create_dir_all(&d).unwrap();
        fs::create_dir_all(root.join("repo/.git")).unwrap();
        let f = d.join(format!("{tool}.toml"));
        fs::write(&f, body).unwrap();
        f.canonicalize().unwrap()
    }

    #[test]
    fn lookup_trusted_changed_and_nested() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path().canonicalize().unwrap();
        let p = paths(&root);
        assert_eq!(
            project_overlay(&root.join("repo"), "t", &p).unwrap(),
            ProjectOverlay::Absent
        );
        let f = project(&root, "t", "a = 1\n");
        let nested = root.join("repo/src/deep");
        fs::create_dir_all(&nested).unwrap();
        assert_eq!(
            project_overlay(&root.join("repo"), "t", &p).unwrap(),
            ProjectOverlay::Untrusted(f.clone())
        );
        let mut s = Store::default();
        s.add(&f, &sha256_hex(b"a = 1\n"));
        s.save(&p).unwrap();
        for cwd in [root.join("repo"), nested] {
            assert_eq!(
                project_overlay(&cwd, "t", &p).unwrap(),
                ProjectOverlay::Trusted(f.clone(), "a = 1\n".into())
            );
        }
        fs::write(&f, "a = 2\n").unwrap();
        assert_eq!(
            project_overlay(&root.join("repo"), "t", &p).unwrap(),
            ProjectOverlay::Untrusted(f)
        );
    }

    #[test]
    fn stops_at_git_root() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path().canonicalize().unwrap();
        let above = root.join(".magic/teach");
        fs::create_dir_all(&above).unwrap();
        fs::write(above.join("t.toml"), "").unwrap();
        let repo = root.join("repo");
        fs::create_dir_all(repo.join("sub")).unwrap();
        fs::write(repo.join(".git"), "gitdir: x").unwrap();
        let p = paths(&root);
        assert_eq!(
            project_overlay(&repo.join("sub"), "t", &p).unwrap(),
            ProjectOverlay::Absent
        );
        assert_eq!(find_root(&repo, teach_dir, |p| p.exists()), None);
    }

    #[test]
    fn run_without_tty_fails() {
        if std::io::stdin().is_terminal() {
            return;
        }
        let td = tempfile::tempdir().unwrap();
        let err = run(false, &paths(td.path())).unwrap_err();
        assert!(err.to_string().contains("human"));
    }
}
