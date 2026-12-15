//! Pure planning for `magic drive`: rclone argv, crypt env, first-sync decision, version floor,
//! dates and host names. No IO. Plan: drive-3-plan.md "Formats" and T4.

use std::path::{Path, PathBuf};

use super::config::Drive;

pub const CAP_TEXT: &str = "too many deletes";
pub const BLOCKED_TEXT: &str = "Must run --resync";
pub const CHECK_FILE: &str = ".magic-drive";
pub const FLOOR: (u32, u32, u32) = (1, 76, 0);

/// Crypt remote name `MAGICDRIVE_<NAME>`.
pub fn crypt_name(drive: &Drive) -> String {
    format!("MAGICDRIVE_{}", drive.name.to_uppercase())
}

/// Env for rclone children (obscured passwords); empty when `!encrypt`.
pub fn crypt_env(drive: &Drive, obscured_pw: &str, obscured_pw2: &str) -> Vec<(String, String)> {
    if !drive.encrypt {
        return vec![];
    }
    let r = crypt_name(drive);
    let v = |k: &str, val: &str| (format!("RCLONE_CONFIG_{r}_{k}"), val.to_string());
    vec![
        v("TYPE", "crypt"),
        v("REMOTE", &drive.remote),
        v("PASSWORD", obscured_pw),
        v("PASSWORD2", obscured_pw2),
        v("FILENAME_ENCODING", drive.name_encoding.as_str()),
    ]
}

/// `<R>:<sub>` (encrypt) or `<remote>/<sub>`.
pub fn remote_path(drive: &Drive, sub: &str) -> String {
    if drive.encrypt {
        format!("{}:{sub}", crypt_name(drive))
    } else if drive.remote.ends_with(':') || drive.remote.ends_with('/') {
        format!("{}{sub}", drive.remote)
    } else {
        format!("{}/{sub}", drive.remote)
    }
}

pub fn data_path(drive: &Drive) -> String {
    remote_path(drive, "data")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub workdir: PathBuf,
    pub filters: PathBuf,
    pub trash_local_root: PathBuf,
}

/// `state_dir` = `$XDG_STATE_HOME/magic`, `data_dir` = `$XDG_DATA_HOME/magic`.
pub fn paths(state_dir: &Path, data_dir: &Path, name: &str) -> Paths {
    let s = state_dir.join("drive").join(name);
    Paths {
        workdir: s.join("bisync"),
        filters: s.join("filters.txt"),
        trash_local_root: data_dir.join("drive").join(name).join("trash"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResyncMode {
    Path1,
    Path2,
    Newer,
}

impl ResyncMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ResyncMode::Path1 => "path1",
            ResyncMode::Path2 => "path2",
            ResyncMode::Newer => "newer",
        }
    }
}

fn s(x: &str) -> String {
    x.to_string()
}

fn common(drive: &Drive, p: &Paths, host: &str, check: bool) -> Vec<String> {
    let mut a = vec![
        s("bisync"),
        drive.local.to_string_lossy().into_owned(),
        data_path(drive),
        s("--workdir"),
        p.workdir.to_string_lossy().into_owned(),
        s("--filters-file"),
        p.filters.to_string_lossy().into_owned(),
    ];
    if check {
        a.extend([s("--check-access"), s("--check-filename"), s(CHECK_FILE)]);
    }
    a.extend([
        s("--resilient"),
        s("--recover"),
        s("--max-lock"),
        s("2m"),
        s("--create-empty-src-dirs"),
        s("--compare"),
        s("size,modtime"),
        s("--conflict-resolve"),
        s("newer"),
        s("--conflict-loser"),
        s("pathname"),
        s("--conflict-suffix"),
        format!("conflict-{host}-{{DateOnly}},conflict-remote-{{DateOnly}}"),
    ]);
    a
}

fn tail(a: &mut Vec<String>, drive: &Drive, p: &Paths, date: &str) {
    a.extend([
        s("--backup-dir1"),
        p.trash_local_root.join(date).to_string_lossy().into_owned(),
        s("--backup-dir2"),
        remote_path(drive, &format!("trash/{date}")),
        s("--transfers"),
        s("4"),
        s("--checkers"),
        s("4"),
    ]);
}

/// Normal run argv (starts with `bisync`).
pub fn bisync_args(
    drive: &Drive,
    p: &Paths,
    host: &str,
    date: &str,
    dry_run: bool,
    force: bool,
) -> Vec<String> {
    let mut a = common(drive, p, host, true);
    a.extend([s("--max-delete"), drive.max_delete.to_string()]);
    tail(&mut a, drive, p, date);
    if dry_run {
        a.push(s("--dry-run"));
    }
    if force {
        a.push(s("--force"));
    }
    a.extend(drive.args.iter().cloned());
    a
}

/// `--resync` run: no check-access, no max-delete.
pub fn resync_args(
    drive: &Drive,
    p: &Paths,
    host: &str,
    date: &str,
    mode: ResyncMode,
) -> Vec<String> {
    let mut a = common(drive, p, host, false);
    tail(&mut a, drive, p, date);
    a.extend([s("--resync"), s("--resync-mode"), s(mode.as_str())]);
    a.extend(drive.args.iter().cloned());
    a
}

/// `drive check` argv: `cryptcheck` (encrypted) or `check`, local against the remote data.
pub fn check_args(drive: &Drive, p: &Paths) -> Vec<String> {
    vec![
        s(if drive.encrypt { "cryptcheck" } else { "check" }),
        drive.local.to_string_lossy().into_owned(),
        data_path(drive),
        s("--filter-from"),
        p.filters.to_string_lossy().into_owned(),
        s("--one-way"),
    ]
}

/// `N` from rclone's `N differences found` line.
pub fn diff_count(stderr: &str) -> Option<u64> {
    stderr.lines().find_map(|l| {
        let t = l.trim();
        let i = t.find(" differences found")?;
        t[..i].rsplit(' ').next()?.parse().ok()
    })
}

/// rclone filters file; `.magic-drive` is always included.
pub fn filters_text(drive: &Drive) -> String {
    let mut t = format!("+ /{CHECK_FILE}\n");
    for e in &drive.exclude {
        t.push_str(&format!("- {e}\n"));
    }
    t
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Missing,
    Empty,
    NonEmpty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitCase {
    Push,
    Pull,
    Merge,
    Refuse,
    Held,
}

/// First-sync decision (round 2, section 4.2).
pub fn init_case(local: Side, remote: Side, has_state: bool, merge: bool) -> InitCase {
    let local_ne = local == Side::NonEmpty;
    match (local_ne, remote == Side::NonEmpty) {
        (_, false) => InitCase::Push,
        (false, true) if has_state => InitCase::Held,
        (false, true) => InitCase::Pull,
        (true, true) if merge => InitCase::Merge,
        (true, true) => InitCase::Refuse,
    }
}

/// Parse `rclone v1.76.1[-suffix]` (first line); Ok(version) when >= FLOOR.
pub fn version_ok(stdout: &str) -> Result<String, String> {
    let line = stdout.lines().next().unwrap_or("").trim();
    let rest = line
        .strip_prefix("rclone v")
        .ok_or_else(|| format!("cannot parse rclone version from {line:?}"))?;
    let num: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let parts: Vec<u32> = num
        .split('.')
        .map(|p| p.parse::<u32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("cannot parse rclone version from {line:?}"))?;
    if parts.len() != 3 {
        return Err(format!("cannot parse rclone version from {line:?}"));
    }
    if (parts[0], parts[1], parts[2]) < FLOOR {
        return Err(format!(
            "rclone {num} is too old: need >= {}.{}.{}",
            FLOOR.0, FLOOR.1, FLOOR.2
        ));
    }
    Ok(num)
}

/// `yyyy-mm-dd` (UTC) from epoch seconds.
pub fn date_from_epoch(secs: u64) -> String {
    let z = (secs / 86400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// D7: lowercase, outside `[a-z0-9-]` -> `-`, trimmed of `-`, empty -> `host`.
pub fn host_clean(raw: &str) -> String {
    let m: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let t = m.trim_matches('-');
    if t.is_empty() {
        "host".into()
    } else {
        t.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive() -> Drive {
        let mut d = Drive::new("docs", Path::new("/home/u/Drive"), "box:drive/docs");
        d.exclude = vec!["*.tmp".into(), "~$*".into()];
        d
    }

    fn p() -> Paths {
        paths(Path::new("/st"), Path::new("/da"), "docs")
    }

    fn v(x: &[&str]) -> Vec<String> {
        x.iter().map(|s| s.to_string()).collect()
    }

    const COMMON_A: [&str; 7] = [
        "bisync",
        "/home/u/Drive",
        "MAGICDRIVE_DOCS:data",
        "--workdir",
        "/st/drive/docs/bisync",
        "--filters-file",
        "/st/drive/docs/filters.txt",
    ];
    const CHECK: [&str; 3] = ["--check-access", "--check-filename", ".magic-drive"];
    const COMMON_B: [&str; 13] = [
        "--resilient",
        "--recover",
        "--max-lock",
        "2m",
        "--create-empty-src-dirs",
        "--compare",
        "size,modtime",
        "--conflict-resolve",
        "newer",
        "--conflict-loser",
        "pathname",
        "--conflict-suffix",
        "conflict-h1-{DateOnly},conflict-remote-{DateOnly}",
    ];
    const TAIL: [&str; 8] = [
        "--backup-dir1",
        "/da/drive/docs/trash/2026-12-11",
        "--backup-dir2",
        "MAGICDRIVE_DOCS:trash/2026-12-11",
        "--transfers",
        "4",
        "--checkers",
        "4",
    ];

    fn cat(parts: &[&[&str]]) -> Vec<String> {
        parts.iter().flat_map(|p| v(p)).collect()
    }

    #[test]
    fn paths_layout() {
        let x = p();
        assert_eq!(x.workdir, Path::new("/st/drive/docs/bisync"));
        assert_eq!(x.filters, Path::new("/st/drive/docs/filters.txt"));
        assert_eq!(x.trash_local_root, Path::new("/da/drive/docs/trash"));
    }

    #[test]
    fn bisync_normal_dry_force() {
        let d = drive();
        let base = cat(&[&COMMON_A, &CHECK, &COMMON_B, &["--max-delete", "25"], &TAIL]);
        assert_eq!(
            bisync_args(&d, &p(), "h1", "2026-12-11", false, false),
            base
        );
        let mut dry = base.clone();
        dry.push("--dry-run".into());
        assert_eq!(bisync_args(&d, &p(), "h1", "2026-12-11", true, false), dry);
        let mut both = dry.clone();
        both.push("--force".into());
        assert_eq!(bisync_args(&d, &p(), "h1", "2026-12-11", true, true), both);
        let mut f = base.clone();
        f.push("--force".into());
        assert_eq!(bisync_args(&d, &p(), "h1", "2026-12-11", false, true), f);
    }

    #[test]
    fn bisync_extra_args_last_and_no_encrypt() {
        let mut d = drive();
        d.encrypt = false;
        d.args = v(&["--bwlimit", "1M"]);
        let a = bisync_args(&d, &p(), "h1", "2026-12-11", false, false);
        assert_eq!(a[2], "box:drive/docs/data");
        assert!(a.contains(&"box:drive/docs/trash/2026-12-11".to_string()));
        assert_eq!(&a[a.len() - 2..], &v(&["--bwlimit", "1M"])[..]);
    }

    #[test]
    fn resync_three_modes() {
        let d = drive();
        for (m, name) in [
            (ResyncMode::Path1, "path1"),
            (ResyncMode::Path2, "path2"),
            (ResyncMode::Newer, "newer"),
        ] {
            let want = cat(&[
                &COMMON_A,
                &COMMON_B,
                &TAIL,
                &["--resync", "--resync-mode", name],
            ]);
            assert_eq!(resync_args(&d, &p(), "h1", "2026-12-11", m), want);
        }
        let a = resync_args(&d, &p(), "h1", "2026-12-11", ResyncMode::Path1);
        assert!(!a.contains(&"--check-access".to_string()));
        assert!(!a.contains(&"--max-delete".to_string()));
    }

    #[test]
    fn check_argv_and_diff_count() {
        let mut d = drive();
        let p = paths(Path::new("/s"), Path::new("/d"), "docs");
        let a = check_args(&d, &p);
        assert_eq!(a[0], "cryptcheck");
        assert_eq!(a[2], "MAGICDRIVE_DOCS:data");
        assert_eq!(a.last().unwrap(), "--one-way");
        d.encrypt = false;
        let a = check_args(&d, &p);
        assert_eq!(
            (a[0].as_str(), a[2].as_str()),
            ("check", "box:drive/docs/data")
        );
        assert_eq!(
            diff_count("2026/12/12 NOTICE: x\n2026/12/12 ERROR : 3 differences found\n"),
            Some(3)
        );
        assert_eq!(diff_count("ERROR : 3 differences found\nx"), Some(3));
        assert_eq!(diff_count("NOTICE: 0 differences found"), Some(0));
        assert_eq!(diff_count("nothing"), None);
    }

    #[test]
    fn crypt_env_table() {
        let d = drive();
        assert_eq!(crypt_name(&d), "MAGICDRIVE_DOCS");
        let e = crypt_env(&d, "o1", "o2");
        let want: Vec<(String, String)> = [
            ("RCLONE_CONFIG_MAGICDRIVE_DOCS_TYPE", "crypt"),
            ("RCLONE_CONFIG_MAGICDRIVE_DOCS_REMOTE", "box:drive/docs"),
            ("RCLONE_CONFIG_MAGICDRIVE_DOCS_PASSWORD", "o1"),
            ("RCLONE_CONFIG_MAGICDRIVE_DOCS_PASSWORD2", "o2"),
            ("RCLONE_CONFIG_MAGICDRIVE_DOCS_FILENAME_ENCODING", "base32"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        assert_eq!(e, want);
        let mut n = drive();
        n.encrypt = false;
        assert!(crypt_env(&n, "o1", "o2").is_empty());
    }

    #[test]
    fn remote_paths() {
        let mut d = drive();
        assert_eq!(data_path(&d), "MAGICDRIVE_DOCS:data");
        assert_eq!(remote_path(&d, "lease/h.1"), "MAGICDRIVE_DOCS:lease/h.1");
        d.encrypt = false;
        assert_eq!(data_path(&d), "box:drive/docs/data");
        assert_eq!(remote_path(&d, "lease"), "box:drive/docs/lease");
        d.remote = "box:".into();
        assert_eq!(data_path(&d), "box:data");
    }

    #[test]
    fn filters() {
        assert_eq!(filters_text(&drive()), "+ /.magic-drive\n- *.tmp\n- ~$*\n");
        let mut d = drive();
        d.exclude = vec![];
        assert_eq!(filters_text(&d), "+ /.magic-drive\n");
    }

    #[test]
    fn init_table() {
        use InitCase::*;
        use Side::*;
        let sides = [Missing, Empty, NonEmpty];
        for l in sides {
            for r in sides {
                for st in [false, true] {
                    for mg in [false, true] {
                        let want = match (l, r) {
                            (_, Missing | Empty) => Push,
                            (Missing | Empty, NonEmpty) if st => Held,
                            (Missing | Empty, NonEmpty) => Pull,
                            (NonEmpty, NonEmpty) if mg => InitCase::Merge,
                            (NonEmpty, NonEmpty) => Refuse,
                        };
                        assert_eq!(init_case(l, r, st, mg), want, "{l:?} {r:?} {st} {mg}");
                    }
                }
            }
        }
    }

    #[test]
    fn versions() {
        assert_eq!(
            version_ok("rclone v1.76.0\n- os/version: x"),
            Ok("1.76.0".into())
        );
        assert_eq!(version_ok("rclone v1.76.1"), Ok("1.76.1".into()));
        assert!(version_ok("rclone v1.75.9").is_err());
        assert_eq!(
            version_ok("rclone v1.80.0-beta.123.abc"),
            Ok("1.80.0".into())
        );
        assert!(version_ok("rclone v1.60.1-DEV").is_err());
        assert!(version_ok("garbage").is_err());
        assert!(version_ok("").is_err());
        assert!(version_ok("rclone v1.76").is_err());
    }

    #[test]
    fn dates() {
        assert_eq!(date_from_epoch(0), "1970-01-01");
        assert_eq!(date_from_epoch(951_782_400), "2000-02-29");
        assert_eq!(date_from_epoch(1_709_164_800), "2024-02-29");
        assert_eq!(date_from_epoch(4_107_542_400), "2100-03-01");
        assert_eq!(date_from_epoch(1_797_000_000), "2026-12-11");
    }

    #[test]
    fn hosts() {
        assert_eq!(host_clean("MyHost.local\n"), "myhost-local");
        assert_eq!(host_clean("  "), "host");
        assert_eq!(host_clean("..."), "host");
        assert_eq!(host_clean("-a_b-"), "a-b");
    }
}
