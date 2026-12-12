//! Mirrors (S3/T12): one-way `rclone sync` copies of the local tree to extra remotes. Pure.
//! Plan: drive-3-plan.md T12. Mirror `n` (1-based) is crypt remote `MAGICDRIVE_<NAME>_M<n>`.

use super::config::Drive;
use super::plan::{self, Paths};

fn s(x: &str) -> String {
    x.to_string()
}

pub fn mirror_name(drive: &Drive, n: usize) -> String {
    format!("{}_M{n}", plan::crypt_name(drive))
}

/// `<R>:sub` of mirror `n` (crypt remote, or `<remote>/sub` when that mirror is plain).
pub fn path(drive: &Drive, n: usize, sub: &str) -> String {
    let m = &drive.mirrors[n - 1];
    let remote = &m.remote;
    if m.encrypt {
        format!("{}:{sub}", mirror_name(drive, n))
    } else if remote.ends_with(':') || remote.ends_with('/') {
        format!("{remote}{sub}")
    } else {
        format!("{remote}/{sub}")
    }
}

/// Crypt env of every encrypted mirror (same key as the drive); plain mirrors get none.
/// The index stays the position in `mirrors` (`M<n>` is stable).
pub fn env(drive: &Drive, obscured_pw: &str, obscured_pw2: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    for (i, m) in drive.mirrors.iter().enumerate() {
        if !m.encrypt {
            continue;
        }
        let remote = &m.remote;
        let r = mirror_name(drive, i + 1);
        let v = |k: &str, val: &str| (format!("RCLONE_CONFIG_{r}_{k}"), val.to_string());
        out.extend([
            v("TYPE", "crypt"),
            v("REMOTE", remote),
            v("PASSWORD", obscured_pw),
            v("PASSWORD2", obscured_pw2),
            v("FILENAME_ENCODING", drive.name_encoding.as_str()),
        ]);
    }
    out
}

/// `rclone sync` argv for mirror `n`. `--max-delete` is rclone's count of files.
pub fn mirror_args(drive: &Drive, n: usize, p: &Paths, date: &str) -> Vec<String> {
    vec![
        s("sync"),
        drive.local.to_string_lossy().into_owned(),
        path(drive, n, "data"),
        s("--filter-from"),
        p.filters.to_string_lossy().into_owned(),
        s("--backup-dir"),
        path(drive, n, &format!("trash/{date}")),
        s("--max-delete"),
        drive.max_delete.to_string(),
        s("--transfers"),
        s("4"),
    ]
}

/// A mirror pass is due when the last one is at least `interval` seconds ago (0 = never ran).
pub fn due(last: u64, now: u64, interval: u64) -> bool {
    last == 0 || now.saturating_sub(last) >= interval
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::drive::config::Mirror;
    use std::path::{Path, PathBuf};

    fn drive(encrypt: bool) -> Drive {
        let mut d = Drive::new("docs", Path::new("/home/u/Drive"), "box:drive/docs");
        d.encrypt = encrypt;
        d.mirrors = ["b2:bucket/docs", "s3:x/"]
            .iter()
            .map(|r| Mirror {
                remote: r.to_string(),
                encrypt,
            })
            .collect();
        d
    }

    fn paths() -> Paths {
        Paths {
            workdir: PathBuf::from("/s/wd"),
            filters: PathBuf::from("/s/f.txt"),
            trash_local_root: PathBuf::from("/d/trash"),
        }
    }

    #[test]
    fn args_golden() {
        assert_eq!(
            mirror_args(&drive(true), 2, &paths(), "2026-12-12"),
            [
                "sync",
                "/home/u/Drive",
                "MAGICDRIVE_DOCS_M2:data",
                "--filter-from",
                "/s/f.txt",
                "--backup-dir",
                "MAGICDRIVE_DOCS_M2:trash/2026-12-12",
                "--max-delete",
                "25",
                "--transfers",
                "4"
            ]
        );
        let a = mirror_args(&drive(false), 2, &paths(), "2026-12-12");
        assert_eq!(a[2], "s3:x/data");
        assert_eq!(a[6], "s3:x/trash/2026-12-12");
        assert_eq!(path(&drive(false), 1, "data"), "b2:bucket/docs/data");
    }

    #[test]
    fn env_per_mirror() {
        let e = env(&drive(true), "o1", "o2");
        assert_eq!(e.len(), 10);
        assert!(e.contains(&(
            "RCLONE_CONFIG_MAGICDRIVE_DOCS_M1_REMOTE".into(),
            "b2:bucket/docs".into()
        )));
        assert!(e.contains(&(
            "RCLONE_CONFIG_MAGICDRIVE_DOCS_M2_PASSWORD2".into(),
            "o2".into()
        )));
        assert!(env(&drive(false), "o1", "o2").is_empty());
    }

    #[test]
    fn mixed_mirrors_keep_index() {
        let mut d = drive(true);
        d.mirrors[0].encrypt = false; // M1 plain, M2 crypt
        assert_eq!(path(&d, 1, "data"), "b2:bucket/docs/data");
        assert_eq!(path(&d, 2, "trash"), "MAGICDRIVE_DOCS_M2:trash");
        let e = env(&d, "o1", "o2");
        assert_eq!(e.len(), 5);
        assert!(e.iter().all(|(k, _)| k.contains("_M2_")));
        let a = mirror_args(&d, 1, &paths(), "2026-12-12");
        assert_eq!(a[2], "b2:bucket/docs/data");
        assert_eq!(a[6], "b2:bucket/docs/trash/2026-12-12");
    }

    #[test]
    fn due_table() {
        assert!(due(0, 5, 3600));
        assert!(!due(1000, 1000 + 3599, 3600));
        assert!(due(1000, 1000 + 3600, 3600));
        assert!(!due(5000, 4000, 3600)); // clock went back
    }
}
