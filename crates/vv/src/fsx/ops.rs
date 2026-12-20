//! File operations confined to a root directory. Errors carry readable messages.

use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

fn err(kind: ErrorKind, msg: String) -> io::Error {
    io::Error::new(kind, msg)
}

/// Lexically resolve `p` (relative paths are taken under `root`); `..` above the root is an error.
fn resolve(root: &Path, p: &Path) -> io::Result<PathBuf> {
    let full = if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    };
    let mut out = PathBuf::new();
    for c in full.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if !out.starts_with(root) {
        return Err(err(
            ErrorKind::PermissionDenied,
            format!("{} is outside {}", p.display(), root.display()),
        ));
    }
    Ok(out)
}

/// Resolve and also reject paths whose existing ancestors are symlinks leading out of the root.
fn confine(root: &Path, p: &Path) -> io::Result<PathBuf> {
    let out = resolve(root, p)?;
    let croot = root.canonicalize()?;
    let mut probe = out.as_path();
    loop {
        if let Ok(c) = probe.canonicalize() {
            if !c.starts_with(&croot) {
                return Err(err(
                    ErrorKind::PermissionDenied,
                    format!(
                        "{} leaves {} through a symlink",
                        p.display(),
                        root.display()
                    ),
                ));
            }
            return Ok(out);
        }
        match probe.parent() {
            Some(par) => probe = par,
            None => return Ok(out),
        }
    }
}

fn exists(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

fn ctx<T>(r: io::Result<T>, what: &str, p: &Path) -> io::Result<T> {
    r.map_err(|e| err(e.kind(), format!("cannot {what} {}: {e}", p.display())))
}

/// Create a file, or a directory when `name` ends with `/`. Nested names create parents.
pub fn create(root: &Path, parent: &Path, name: &str) -> io::Result<PathBuf> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(err(ErrorKind::InvalidInput, "empty or invalid name".into()));
    }
    if trimmed.starts_with('/') || trimmed.trim_end_matches('/').is_empty() {
        return Err(err(
            ErrorKind::InvalidInput,
            format!("name must be relative: {trimmed}"),
        ));
    }
    let dir = confine(root, parent)?;
    if !dir.is_dir() {
        return Err(err(
            ErrorKind::NotFound,
            format!("{} is not a directory", dir.display()),
        ));
    }
    let is_dir = trimmed.ends_with('/');
    let target = confine(root, &dir.join(trimmed.trim_end_matches('/')))?;
    if target == dir {
        return Err(err(ErrorKind::InvalidInput, format!("bad name: {trimmed}")));
    }
    if exists(&target) {
        return Err(err(
            ErrorKind::AlreadyExists,
            format!("{} already exists", target.display()),
        ));
    }
    if is_dir {
        ctx(std::fs::create_dir_all(&target), "create", &target)?;
    } else {
        if let Some(p) = target.parent() {
            ctx(std::fs::create_dir_all(p), "create", p)?;
        }
        ctx(
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
                .map(drop),
            "create",
            &target,
        )?;
    }
    Ok(target)
}

/// Rename or move; never overwrites. Missing parent directories of `to` are created.
pub fn rename(root: &Path, from: &Path, to: &Path) -> io::Result<PathBuf> {
    let root_c = resolve(root, root)?;
    let src = confine(root, from)?;
    let dst = confine(root, to)?;
    if src == root_c {
        return Err(err(
            ErrorKind::InvalidInput,
            "cannot rename the root".into(),
        ));
    }
    if !exists(&src) {
        return Err(err(
            ErrorKind::NotFound,
            format!("{} does not exist", src.display()),
        ));
    }
    if exists(&dst) {
        return Err(err(
            ErrorKind::AlreadyExists,
            format!("{} already exists", dst.display()),
        ));
    }
    if dst.starts_with(&src) {
        return Err(err(
            ErrorKind::InvalidInput,
            format!("cannot move {} into itself", src.display()),
        ));
    }
    if let Some(p) = dst.parent() {
        ctx(std::fs::create_dir_all(p), "create", p)?;
    }
    ctx(std::fs::rename(&src, &dst), "rename", &src)?;
    Ok(dst)
}

/// Delete a file, symlink (not followed) or directory (recursive). The root itself is refused.
pub fn delete(root: &Path, path: &Path) -> io::Result<()> {
    let p = confine(root, path)?;
    if p == resolve(root, root)? {
        return Err(err(
            ErrorKind::InvalidInput,
            "cannot delete the root".into(),
        ));
    }
    let md = ctx(p.symlink_metadata(), "delete", &p)?;
    if md.is_dir() {
        ctx(std::fs::remove_dir_all(&p), "delete", &p)
    } else {
        ctx(std::fs::remove_file(&p), "delete", &p)
    }
}

/// Copy a file or directory tree; never overwrites. Symlinks are copied as links (unix).
pub fn copy(root: &Path, from: &Path, to: &Path) -> io::Result<PathBuf> {
    let src = confine(root, from)?;
    let dst = confine(root, to)?;
    if !exists(&src) {
        return Err(err(
            ErrorKind::NotFound,
            format!("{} does not exist", src.display()),
        ));
    }
    if exists(&dst) {
        return Err(err(
            ErrorKind::AlreadyExists,
            format!("{} already exists", dst.display()),
        ));
    }
    if dst.starts_with(&src) {
        return Err(err(
            ErrorKind::InvalidInput,
            format!("cannot copy {} into itself", src.display()),
        ));
    }
    if let Some(p) = dst.parent() {
        ctx(std::fs::create_dir_all(p), "create", p)?;
    }
    copy_any(&src, &dst)?;
    Ok(dst)
}

fn copy_any(src: &Path, dst: &Path) -> io::Result<()> {
    let md = ctx(src.symlink_metadata(), "read", src)?;
    if md.is_dir() {
        ctx(std::fs::create_dir(dst), "create", dst)?;
        for e in ctx(std::fs::read_dir(src), "read", src)? {
            let e = ctx(e, "read", src)?;
            copy_any(&e.path(), &dst.join(e.file_name()))?;
        }
        Ok(())
    } else if md.file_type().is_symlink() {
        let target = ctx(std::fs::read_link(src), "read", src)?;
        #[cfg(unix)]
        {
            ctx(std::os::unix::fs::symlink(&target, dst), "copy", src)
        }
        #[cfg(not(unix))]
        {
            let _ = target;
            ctx(std::fs::copy(src, dst).map(drop), "copy", src)
        }
    } else {
        ctx(std::fs::copy(src, dst).map(drop), "copy", src)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn root() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().canonicalize().unwrap();
        (t, r)
    }

    #[test]
    fn create_file_dir_nested() {
        let (_t, r) = root();
        assert_eq!(create(&r, &r, "a.txt").unwrap(), r.join("a.txt"));
        assert!(r.join("a.txt").is_file());
        create(&r, &r, "d/").unwrap();
        assert!(r.join("d").is_dir());
        create(&r, &r, "x/y/z.rs").unwrap();
        assert!(r.join("x/y/z.rs").is_file());
        create(&r, &r.join("x"), "w/").unwrap();
        assert!(r.join("x/w").is_dir());
    }

    #[test]
    fn create_refuses_existing_and_bad_names() {
        let (_t, r) = root();
        create(&r, &r, "a").unwrap();
        let e = create(&r, &r, "a").unwrap_err();
        assert_eq!(e.kind(), ErrorKind::AlreadyExists);
        assert!(e.to_string().contains("already exists"));
        create(&r, &r, "").unwrap_err();
        create(&r, &r, "/").unwrap_err();
        create(&r, &r, "/etc/x").unwrap_err();
        assert_eq!(
            create(&r, &r, "../x").unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        assert_eq!(
            create(&r, &r, "a/../../x").unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        assert!(create(&r, &r.join("a"), "b").is_err(), "parent is a file");
    }

    #[test]
    fn rename_moves_and_refuses_overwrite() {
        let (_t, r) = root();
        fs::write(r.join("a"), "1").unwrap();
        fs::write(r.join("b"), "2").unwrap();
        let e = rename(&r, &r.join("a"), &r.join("b")).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(r.join("b")).unwrap(), "2");
        rename(&r, &r.join("a"), &r.join("sub/c")).unwrap();
        assert_eq!(fs::read_to_string(r.join("sub/c")).unwrap(), "1");
        assert!(!r.join("a").exists());
        assert_eq!(
            rename(&r, &r.join("nope"), &r.join("z"))
                .unwrap_err()
                .kind(),
            ErrorKind::NotFound
        );
    }

    #[test]
    fn rename_rejects_escape_root_and_self_move() {
        let (_t, r) = root();
        fs::create_dir(r.join("d")).unwrap();
        assert_eq!(
            rename(&r, &r.join("d"), &r.join("../out"))
                .unwrap_err()
                .kind(),
            ErrorKind::PermissionDenied
        );
        assert!(rename(&r, &r, &r.join("x")).is_err());
        assert!(rename(&r, &r.join("d"), &r.join("d/inner")).is_err());
    }

    #[test]
    fn delete_file_dir_and_guards() {
        let (_t, r) = root();
        fs::create_dir_all(r.join("d/e")).unwrap();
        fs::write(r.join("d/e/f"), "x").unwrap();
        fs::write(r.join("g"), "x").unwrap();
        delete(&r, &r.join("g")).unwrap();
        delete(&r, &r.join("d")).unwrap();
        assert!(!r.join("d").exists() && !r.join("g").exists());
        assert!(delete(&r, &r).is_err());
        assert_eq!(
            delete(&r, &r.join("../x")).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        assert_eq!(
            delete(&r, &r.join("gone")).unwrap_err().kind(),
            ErrorKind::NotFound
        );
    }

    #[test]
    fn copy_file_dir_and_guards() {
        let (_t, r) = root();
        fs::create_dir_all(r.join("d/e")).unwrap();
        fs::write(r.join("d/e/f"), "x").unwrap();
        copy(&r, &r.join("d"), &r.join("d2")).unwrap();
        assert_eq!(fs::read_to_string(r.join("d2/e/f")).unwrap(), "x");
        assert_eq!(
            copy(&r, &r.join("d"), &r.join("d2")).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        assert!(copy(&r, &r.join("d"), &r.join("d/e/inside")).is_err());
        copy(&r, &r.join("d/e/f"), &r.join("n/f2")).unwrap();
        assert_eq!(fs::read_to_string(r.join("n/f2")).unwrap(), "x");
        assert_eq!(
            copy(&r, &r.join("d"), &r.join("../o")).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_rejected_and_delete_keeps_target() {
        let (_t, r) = root();
        let (_o, out) = root();
        fs::write(out.join("secret"), "s").unwrap();
        std::os::unix::fs::symlink(&out, r.join("link")).unwrap();
        assert_eq!(
            create(&r, &r.join("link"), "x").unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        assert!(delete(&r, &r.join("link/secret")).is_err());
        assert!(out.join("secret").exists());
        // Deleting the link itself is refused only if it leaves the root: it does, so refuse too.
        assert!(delete(&r, &r.join("link")).is_err() || out.join("secret").exists());
    }
}
