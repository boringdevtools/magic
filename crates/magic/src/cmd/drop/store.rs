//! Safe names, `.part` files, all-or-nothing publish (D11, D12).

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const MAX_NAME: usize = 200;
const MAX_EXT: usize = 20;
const MAX_SUFFIX: u32 = 10_000;
const PART_PREFIX: &str = ".magic-drop-";
const PART_SUFFIX: &str = ".part";
const STALE: Duration = Duration::from_secs(24 * 60 * 60);

/// A safe file name (D12) for a name sent by the peer.
pub fn clean_name(name: &str, now: u64) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let kept: String = last.chars().filter(|&c| !is_hidden(c)).collect();
    let kept = kept.trim_matches(is_edge);
    if kept.is_empty() {
        return format!("drop-{now}");
    }
    fit(kept, "")
}

/// Control chars, line separators and bidi marks (ZWJ stays).
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn is_edge(c: char) -> bool {
    c == '.' || c.is_whitespace()
}

/// Stem + `suffix` + extension in `MAX_NAME` bytes. `name` is already trimmed.
fn fit(name: &str, suffix: &str) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i - 1 <= MAX_EXT => name.split_at(i),
        _ => (name, ""),
    };
    let room = MAX_NAME.saturating_sub(ext.len() + suffix.len());
    let stem = if stem.len() > room {
        stem[..stem.floor_char_boundary(room)].trim_end_matches(is_edge)
    } else {
        stem
    };
    format!("{stem}{suffix}{ext}")
}

/// The files of one request: all are published, or none.
pub struct Batch {
    dir: PathBuf,
    /// (part path, clean target name)
    parts: Vec<(PathBuf, String)>,
    /// The only open part, so a batch uses one fd.
    open: Option<File>,
    /// A part could not be synced: never publish.
    broken: bool,
}

impl Batch {
    pub fn new(dir: &Path) -> Batch {
        Batch {
            dir: dir.to_path_buf(),
            parts: Vec::new(),
            open: None,
            broken: false,
        }
    }

    /// Starts the next part; the one before is synced and closed.
    pub fn file(&mut self, name: &str) -> io::Result<&mut File> {
        self.close()?;
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|e| io::Error::other(e.to_string()))?;
        let hex = format!("{:032x}", u128::from_ne_bytes(random));
        let path = self.dir.join(format!("{PART_PREFIX}{hex}{PART_SUFFIX}"));
        // Recorded first, so no failure can leak the part.
        self.parts.push((path.clone(), clean_name(name, now)));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => Ok(self.open.insert(file)),
            Err(e) => {
                // Not created by us: do not remove it later.
                self.parts.pop();
                Err(e)
            }
        }
    }

    fn close(&mut self) -> io::Result<()> {
        if let Some(file) = self.open.take() {
            file.sync_all().inspect_err(|_| self.broken = true)?;
        }
        Ok(())
    }

    /// Moves every part to its name, without replacing anything.
    pub fn publish(mut self) -> io::Result<Vec<String>> {
        self.close()?;
        if self.broken {
            return Err(io::Error::other("a part was not written to disk"));
        }
        let mut done = Vec::with_capacity(self.parts.len());
        let result = self
            .parts
            .iter()
            .try_for_each(|(part, name)| {
                done.push(publish_one(&self.dir, part, name)?);
                Ok(())
            })
            .and_then(|()| File::open(&self.dir)?.sync_all());
        if let Err(e) = result {
            for name in &done {
                let _ = fs::remove_file(self.dir.join(name));
            }
            return Err(e); // `Drop` removes the parts
        }
        self.parts.clear();
        Ok(done)
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.open = None;
        for (part, _) in &self.parts {
            let _ = fs::remove_file(part);
        }
    }
}

/// Returns the name used: `name`, else `name-2.ext`, `name-3.ext`, ...
fn publish_one(dir: &Path, part: &Path, name: &str) -> io::Result<String> {
    for n in 1..=MAX_SUFFIX {
        let candidate = match n {
            1 => name.to_string(),
            _ => fit(name, &format!("-{n}")),
        };
        match rename_no_replace(part, &dir.join(&candidate)) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many files with this name",
    ))
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use nix::errno::Errno;
    use nix::fcntl::{AT_FDCWD, RenameFlags, renameat2};
    match renameat2(AT_FDCWD, from, AT_FDCWD, to, RenameFlags::RENAME_NOREPLACE) {
        Ok(()) => Ok(()),
        // Old kernel, or a file system without the flag.
        Err(Errno::EINVAL | Errno::ENOSYS) => link_no_replace(from, to),
        Err(e) => Err(e.into()),
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    link_no_replace(from, to)
}

/// `hard_link` fails if `to` exists, also as a dangling symlink.
fn link_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    fs::hard_link(from, to)?;
    fs::remove_file(from).inspect_err(|_| {
        let _ = fs::remove_file(to);
    })
}

/// Removes old `.part` files left by a killed run. Best effort.
pub fn sweep(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.as_encoded_bytes();
        if !name.starts_with(PART_PREFIX.as_bytes()) || !name.ends_with(PART_SUFFIX.as_bytes()) {
            continue;
        }
        // `DirEntry::metadata` does not follow symlinks.
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let age = meta.modified().ok().and_then(|t| t.elapsed().ok());
        if meta.is_file() && age.is_some_and(|a| a > STALE) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Bytes a normal user can still write on the disk of `dir`.
// The statvfs field types differ between Linux and macOS.
#[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
pub fn free_bytes(dir: &Path) -> io::Result<u64> {
    let stat = nix::sys::statvfs::statvfs(dir)?;
    Ok((stat.blocks_available() as u64).saturating_mul(stat.fragment_size() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use tempfile::tempdir;

    fn list(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        v.sort();
        v
    }

    fn put(batch: &mut Batch, name: &str, data: &[u8]) {
        batch.file(name).unwrap().write_all(data).unwrap();
    }

    #[test]
    fn clean_name_table() {
        let cases = [
            ("IMG_0001.HEIC", "IMG_0001.HEIC"),
            ("../../.bashrc", "bashrc"),
            ("C:\\x\\a.txt", "a.txt"),
            ("a/b\\c", "c"),
            ("a\0b\n\t\x7f\u{85}.txt", "ab.txt"),
            ("😀 cat.jpg", "😀 cat.jpg"),
            ("👨\u{200d}👩.png", "👨\u{200d}👩.png"),
            ("a\u{202e}gpj.\u{2066}exe", "agpj.exe"),
            (
                "\u{61c}\u{200e}\u{200f}\u{202a}\u{2069}x\u{2028}\u{2029}",
                "x",
            ),
            (" . .. name.txt . . ", "name.txt"),
            ("\u{3000}.\u{a0}x", "x"),
            ("", "drop-7"),
            (".", "drop-7"),
            ("..", "drop-7"),
            ("dir/", "drop-7"),
            (" . \u{202e}\0 ", "drop-7"),
        ];
        for (input, want) in cases {
            assert_eq!(clean_name(input, 7), want, "{input:?}");
        }
    }

    #[test]
    fn clean_name_cuts_long_names() {
        let n = clean_name(&"a".repeat(5000), 0);
        assert_eq!(n, "a".repeat(200));
        let n = clean_name(&format!("{}.jpg", "a".repeat(5000)), 0);
        assert_eq!(n, format!("{}.jpg", "a".repeat(196)));
        // char boundary: 4-byte chars, 196 bytes left for the stem
        let n = clean_name(&format!("x{}.jpg", "😀".repeat(100)), 0);
        assert_eq!(n, format!("x{}.jpg", "😀".repeat(48)));
        // a 20 byte extension is kept, 21 is not
        let ext = "e".repeat(20);
        let n = clean_name(&format!("{}.{ext}", "a".repeat(300)), 0);
        assert_eq!(n, format!("{}.{ext}", "a".repeat(179)));
        let n = clean_name(&format!("{}.{ext}e", "a".repeat(300)), 0);
        assert_eq!(n, "a".repeat(200));
        // the cut leaves a dot or space at the end: trim again
        let n = clean_name(&format!("{}. .{}", "a".repeat(198), "b".repeat(40)), 0);
        assert_eq!(n, "a".repeat(198));
        let n = clean_name(&format!("{} {}.jpg", "a".repeat(195), "b".repeat(40)), 0);
        assert_eq!(n, format!("{}.jpg", "a".repeat(195)));
    }

    #[test]
    fn publish_writes_the_files_with_mode_0600() {
        let dir = tempdir().unwrap();
        let mut b = Batch::new(dir.path());
        put(&mut b, "../a.txt", b"one");
        put(&mut b, "b.txt", b"two");
        let parts = list(dir.path());
        assert_eq!(parts.len(), 2);
        for p in &parts {
            let hex = p.strip_prefix(PART_PREFIX).unwrap();
            let hex = hex.strip_suffix(PART_SUFFIX).unwrap();
            assert_eq!(hex.len(), 32);
            assert!(hex.bytes().all(|c| c.is_ascii_hexdigit()));
            let mode = fs::metadata(dir.path().join(p)).unwrap().permissions();
            assert_eq!(mode.mode() & 0o777, 0o600);
        }
        assert_eq!(b.publish().unwrap(), ["a.txt", "b.txt"]);
        assert_eq!(list(dir.path()), ["a.txt", "b.txt"]);
        assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), b"one");
        assert_eq!(fs::read(dir.path().join("b.txt")).unwrap(), b"two");
    }

    #[test]
    fn same_name_twice_keeps_both() {
        let dir = tempdir().unwrap();
        let mut b = Batch::new(dir.path());
        put(&mut b, "IMG.HEIC", b"1");
        put(&mut b, "IMG.HEIC", b"2");
        put(&mut b, "noext", b"3");
        put(&mut b, "noext", b"4");
        assert_eq!(
            b.publish().unwrap(),
            ["IMG.HEIC", "IMG-2.HEIC", "noext", "noext-2"]
        );
        assert_eq!(fs::read(dir.path().join("IMG.HEIC")).unwrap(), b"1");
        assert_eq!(fs::read(dir.path().join("IMG-2.HEIC")).unwrap(), b"2");
    }

    #[test]
    fn suffixed_name_stays_within_the_limit() {
        let dir = tempdir().unwrap();
        let long = format!("{}.jpg", "a".repeat(300));
        let mut b = Batch::new(dir.path());
        put(&mut b, &long, b"1");
        put(&mut b, &long, b"2");
        let names = b.publish().unwrap();
        assert_eq!(names[1], format!("{}-2.jpg", "a".repeat(194)));
        assert_eq!(names[1].len(), MAX_NAME);
    }

    #[test]
    fn same_name_in_two_threads_keeps_both() {
        let dir = tempdir().unwrap();
        for i in 0..50 {
            let name = format!("f{i}.bin");
            let gate = std::sync::Barrier::new(2);
            std::thread::scope(|s| {
                for data in [b"a", b"b"] {
                    let (dir, name, gate) = (dir.path(), &name, &gate);
                    s.spawn(move || {
                        let mut b = Batch::new(dir);
                        put(&mut b, name, data);
                        gate.wait();
                        b.publish().unwrap();
                    });
                }
            });
            let mut got = [
                fs::read(dir.path().join(&name)).unwrap(),
                fs::read(dir.path().join(format!("f{i}-2.bin"))).unwrap(),
            ];
            got.sort();
            assert_eq!(got, [b"a", b"b"]);
        }
        assert_eq!(list(dir.path()).len(), 100);
    }

    #[test]
    fn drop_leaves_an_empty_dir() {
        let dir = tempdir().unwrap();
        let mut b = Batch::new(dir.path());
        put(&mut b, "a", b"1");
        put(&mut b, "b", b"2");
        drop(b);
        assert!(list(dir.path()).is_empty());
    }

    #[test]
    fn failed_publish_leaves_nothing() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("a"), b"old").unwrap();
        let mut b = Batch::new(dir.path());
        put(&mut b, "a", b"1");
        put(&mut b, "b", b"2");
        put(&mut b, "c", b"3");
        fs::remove_file(&b.parts[1].0).unwrap();
        let err = b.publish().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(list(dir.path()), ["a"]);
        assert_eq!(fs::read(dir.path().join("a")).unwrap(), b"old");
    }

    #[test]
    fn broken_batch_is_not_published() {
        let dir = tempdir().unwrap();
        let mut b = Batch::new(dir.path());
        put(&mut b, "a", b"1");
        b.broken = true;
        assert!(b.publish().is_err());
        assert!(list(dir.path()).is_empty());
    }

    #[test]
    fn missing_dir_is_an_error() {
        let dir = tempdir().unwrap();
        let mut b = Batch::new(&dir.path().join("no"));
        assert_eq!(b.file("a").unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(b.parts.is_empty());
    }

    #[test]
    fn existing_file_and_dangling_symlink_are_untouched() {
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let target = outside.path().join("nothing");
        fs::write(dir.path().join("a.txt"), b"old").unwrap();
        symlink(&target, dir.path().join("l.txt")).unwrap();
        let mut b = Batch::new(dir.path());
        put(&mut b, "a.txt", b"new");
        put(&mut b, "l.txt", b"new");
        assert_eq!(b.publish().unwrap(), ["a-2.txt", "l-2.txt"]);
        assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), b"old");
        assert_eq!(fs::read_link(dir.path().join("l.txt")).unwrap(), target);
        assert!(!target.exists());
    }

    #[test]
    fn link_fallback_does_not_replace() {
        let dir = tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        fs::write(&from, b"new").unwrap();
        symlink("nothing", &to).unwrap();
        let err = link_no_replace(&from, &to).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        fs::remove_file(&to).unwrap();
        link_no_replace(&from, &to).unwrap();
        assert_eq!(list(dir.path()), ["to"]);
    }

    #[test]
    fn sweep_removes_only_old_part_files() {
        let dir = tempdir().unwrap();
        let old = SystemTime::now() - STALE - Duration::from_secs(60);
        let age = |name: &str| {
            let f = File::create(dir.path().join(name)).unwrap();
            f.set_modified(old).unwrap();
        };
        age(".magic-drop-old.part");
        age("old.part");
        age(".magic-drop-old.txt");
        File::create(dir.path().join(".magic-drop-new.part")).unwrap();
        fs::create_dir(dir.path().join(".magic-drop-dir.part")).unwrap();
        File::open(dir.path().join(".magic-drop-dir.part"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        symlink("old.part", dir.path().join(".magic-drop-link.part")).unwrap();
        sweep(dir.path());
        assert_eq!(
            list(dir.path()),
            [
                ".magic-drop-dir.part",
                ".magic-drop-link.part",
                ".magic-drop-new.part",
                ".magic-drop-old.txt",
                "old.part",
            ]
        );
        sweep(&dir.path().join("no"));
    }

    #[test]
    fn free_bytes_of_a_dir() {
        let dir = tempdir().unwrap();
        assert!(free_bytes(dir.path()).unwrap() > 0);
        assert!(free_bytes(&dir.path().join("no")).is_err());
    }
}
