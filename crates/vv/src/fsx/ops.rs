//! File operations confined to a root directory. Errors carry readable messages.

use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

fn err(kind: ErrorKind, msg: String) -> io::Error {
    io::Error::new(kind, msg)
}

fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Lexically resolve `p` (relative paths are taken under `root`); `..` above the root is an error.
pub(super) fn resolve(root: &Path, p: &Path) -> io::Result<PathBuf> {
    let root = normalize(root);
    let full = if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    };
    let out = normalize(&full);
    if !out.starts_with(&root) {
        return Err(err(
            ErrorKind::PermissionDenied,
            format!("{} is outside {}", p.display(), root.display()),
        ));
    }
    Ok(out)
}

fn leaves(p: &Path, root: &Path) -> io::Error {
    err(
        ErrorKind::PermissionDenied,
        format!(
            "{} leaves {} through a symlink",
            p.display(),
            root.display()
        ),
    )
}

/// Resolve and also reject paths whose existing ancestors (leaf included) are symlinks leading
/// out of the root, or dangling symlinks.
fn confine(root: &Path, p: &Path) -> io::Result<PathBuf> {
    let out = resolve(root, p)?;
    let croot = root.canonicalize()?;
    let mut probe = out.as_path();
    loop {
        match probe.canonicalize() {
            Ok(c) => {
                if !c.starts_with(&croot) {
                    return Err(leaves(p, root));
                }
                return Ok(out);
            }
            Err(_) => {
                if probe.symlink_metadata().is_ok() {
                    return Err(leaves(p, root)); // dangling link
                }
            }
        }
        match probe.parent() {
            Some(par) => probe = par,
            None => return Ok(out),
        }
    }
}

/// Like `confine`, but the final component is never followed (a symlink is itself the entry).
fn confine_entry(root: &Path, p: &Path) -> io::Result<PathBuf> {
    let out = resolve(root, p)?;
    if out == normalize(root) {
        return Ok(out);
    }
    if let Some(parent) = out.parent() {
        confine(root, parent)?;
    }
    Ok(out)
}

/// Canonical form of an entry that may not exist yet: canonical existing ancestor + the rest.
fn canon_entry(p: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut cur = p;
    loop {
        let is_leaf = rest.is_empty();
        let followable = !is_leaf || cur.symlink_metadata().is_err();
        if let Some(c) = cur.canonicalize().ok().filter(|_| followable) {
            return rest.iter().rev().fold(c, |a, n| a.join(n));
        }
        match (cur.file_name(), cur.parent()) {
            (Some(n), Some(par)) => {
                rest.push(n.to_owned());
                cur = par;
            }
            _ => return p.to_path_buf(),
        }
    }
}

fn into_itself(src: &Path, dst: &Path) -> bool {
    dst.starts_with(src) || canon_entry(dst).starts_with(canon_entry(src))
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
    let target = confine_entry(root, &dir.join(trimmed.trim_end_matches('/')))?;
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
    let src = confine_entry(root, from)?;
    let dst = confine_entry(root, to)?;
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
    if into_itself(&src, &dst) {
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
    let p = confine_entry(root, path)?;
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
    let src = confine_entry(root, from)?;
    let dst = confine_entry(root, to)?;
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
    if into_itself(&src, &dst) {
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
            ctx(std::os::unix::fs::symlink(&target, dst), "create", dst)
        }
        #[cfg(not(unix))]
        {
            let _ = target;
            ctx(std::fs::copy(src, dst).map(drop), "copy to", dst)
        }
    } else {
        ctx(std::fs::copy(src, dst).map(drop), "copy to", dst)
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
    mod links {
        use super::*;
        use std::os::unix::fs::symlink;

        fn two() -> (tempfile::TempDir, PathBuf, tempfile::TempDir, PathBuf) {
            let (t, r) = root();
            let (o, out) = root();
            fs::write(out.join("secret"), "s").unwrap();
            symlink(&out, r.join("link")).unwrap();
            (t, r, o, out)
        }

        #[test]
        fn delete_link_removes_only_link() {
            let (_t, r, _o, out) = two();
            delete(&r, &r.join("link")).unwrap();
            assert!(r.join("link").symlink_metadata().is_err());
            assert!(out.join("secret").exists() && out.exists());
        }

        #[test]
        fn delete_through_link_refused() {
            let (_t, r, _o, out) = two();
            assert!(delete(&r, &r.join("link/secret")).is_err());
            assert_eq!(fs::read_to_string(out.join("secret")).unwrap(), "s");
        }

        #[test]
        fn create_through_link_refused() {
            let (_t, r, _o, out) = two();
            for n in ["link/x", "link/sub/x"] {
                assert_eq!(
                    create(&r, &r, n).unwrap_err().kind(),
                    ErrorKind::PermissionDenied
                );
            }
            assert!(!out.join("x").exists() && !out.join("sub").exists());
        }

        #[test]
        fn dangling_link() {
            let (_t, r) = root();
            symlink(r.join("../nowhere-vv"), r.join("dang")).unwrap();
            assert_eq!(
                create(&r, &r, "dang/x").unwrap_err().kind(),
                ErrorKind::PermissionDenied
            );
            delete(&r, &r.join("dang")).unwrap();
            assert!(r.join("dang").symlink_metadata().is_err());
        }

        #[test]
        fn link_to_dir_inside_root_is_ok_parent() {
            let (_t, r) = root();
            fs::create_dir(r.join("d")).unwrap();
            symlink(r.join("d"), r.join("ln")).unwrap();
            create(&r, &r, "ln/x").unwrap();
            assert!(r.join("d/x").is_file());
        }

        #[test]
        fn rename_and_copy_link_itself() {
            let (_t, r, _o, out) = two();
            copy(&r, &r.join("link"), &r.join("link3")).unwrap();
            assert_eq!(
                fs::read_link(r.join("link3")).unwrap(),
                fs::read_link(r.join("link")).unwrap()
            );
            rename(&r, &r.join("link"), &r.join("link2")).unwrap();
            assert!(r.join("link").symlink_metadata().is_err());
            assert!(r.join("link2").symlink_metadata().is_ok());
            assert!(out.join("secret").exists());
        }

        #[test]
        fn copy_into_itself_via_link() {
            let (_t, r) = root();
            fs::create_dir(r.join("d")).unwrap();
            symlink(r.join("d"), r.join("ln")).unwrap();
            assert!(copy(&r, &r.join("d"), &r.join("ln/x")).is_err());
            assert!(rename(&r, &r.join("d"), &r.join("ln/x")).is_err());
            assert!(!r.join("d/x").exists());
        }
    }
}
