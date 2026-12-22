//! One open file: editor buffer + highlight cache.

use super::git::BufGit;
use crate::hl;
use palette_edit::{Cmd, Editor, MAX_TEXT, Options, Outcome, Pos};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub struct Buf {
    pub path: PathBuf,
    pub editor: Editor,
    pub read_only: bool,
    /// None = no known language.
    pub hl: Option<hl::Cache>,
    hl_rev: Option<u64>,
    /// Text area size last sent to the editor.
    size: (usize, usize),
    /// Indent unit detected on open: a tab or some spaces.
    pub indent: String,
    /// First visible display cell (horizontal scroll).
    pub hscroll: usize,
    /// Highlighting allowed (false for binary / oversize placeholders).
    lang_ok: bool,
    pub(super) git: BufGit,
    /// A git operation changed the file under unsaved work: saving needs `:w!`.
    pub(super) stale: bool,
    /// The file as last read or written.
    pub(crate) disk: Stamp,
    /// The status line already said that the file changed.
    pub(crate) warned: bool,
}

/// mtime + length; None = no such file.
pub(crate) type Stamp = Option<(SystemTime, u64)>;

pub(crate) fn stamp(path: &Path) -> Stamp {
    let m = fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

pub(crate) fn pick_lang(path: &Path, first_line: &str, ok: bool) -> Option<hl::Lang> {
    hl::Lang::from_path(path)
        .or_else(|| hl::Lang::from_first_line(first_line))
        .filter(|_| ok)
}

/// Tabs when most indented lines use them, else the smallest step of space indent, else the
/// usual width of the language.
fn detect_indent(text: &str, lang: Option<hl::Lang>) -> String {
    let (mut tabs, mut spaces, mut step, mut prev) = (0, 0, usize::MAX, 0);
    for l in text.lines().take(2000).filter(|l| !l.trim().is_empty()) {
        if l.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let n = l.len() - l.trim_start_matches(' ').len();
        spaces += usize::from(n > 0);
        // One space is comment alignment, not a step.
        if n >= prev + 2 {
            step = step.min(n - prev);
        }
        prev = n;
    }
    if tabs > spaces || (tabs > 0 && step == usize::MAX) {
        return "\t".into();
    }
    use hl::Lang::*;
    let default = match lang {
        Some(Json | Yaml | Js | Ts | Html | Css) => 2,
        _ => 4,
    };
    " ".repeat(if step <= 8 { step } else { default })
}

impl Buf {
    /// Read `path`; binary/non-UTF-8/oversize files become a read-only view.
    /// Returns the buffer and an optional note for the status line.
    pub fn open(path: &Path) -> io::Result<(Buf, Option<String>)> {
        let meta = fs::metadata(path)?;
        if !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        let len = meta.len() as usize;
        let (text, note) = if len > MAX_TEXT {
            (format!("[file too large: {len} bytes]"), Some("too large"))
        } else {
            let mut bytes = Vec::with_capacity(len);
            fs::File::open(path)?.read_to_end(&mut bytes)?;
            if bytes.iter().take(8192).any(|&b| b == 0) {
                ("[binary file]".to_string(), Some("binary"))
            } else {
                match String::from_utf8(bytes) {
                    Ok(t) => (t, None),
                    Err(e) => (
                        String::from_utf8_lossy(e.as_bytes()).into_owned(),
                        Some("not UTF-8"),
                    ),
                }
            }
        };
        let read_only = note.is_some();
        let lang_ok = !read_only || note == Some("not UTF-8");
        let lang = pick_lang(path, text.lines().next().unwrap_or(""), lang_ok);
        let opts = Options {
            wrap: false,
            read_only,
            ..Options::default()
        };
        let indent = detect_indent(&text, lang);
        let buf = Buf {
            indent,
            path: path.to_path_buf(),
            editor: Editor::new(&text, opts),
            read_only,
            hl: lang.map(hl::Cache::new),
            hl_rev: None,
            size: (80, 24),
            hscroll: 0,
            lang_ok,
            git: BufGit::default(),
            stale: false,
            disk: meta.modified().ok().map(|t| (t, meta.len())),
            warned: false,
        };
        Ok((buf, note.map(|n| format!("read-only: {n}"))))
    }

    /// Retarget after a rename: the language follows the new name.
    pub fn set_path(&mut self, path: PathBuf) {
        let first = self.editor.buffer().line(0).to_string();
        self.hl = pick_lang(&path, &first, self.lang_ok).map(hl::Cache::new);
        self.hl_rev = None;
        self.path = path;
    }

    /// Tell the editor the text area size (cells).
    pub fn resize(&mut self, cols: usize, rows: usize, now: u64) {
        if self.size != (cols, rows) {
            self.size = (cols, rows);
            self.editor.command(Cmd::Resize { cols, rows }, now);
        }
    }

    /// Bring the highlight cache up to date (full relex when the text changed).
    pub fn sync_hl(&mut self) {
        let rev = self.editor.rev();
        if self.hl_rev == Some(rev) {
            return;
        }
        self.hl_rev = Some(rev);
        if let Some(c) = &mut self.hl {
            let mut fresh = hl::Cache::new(c.lang());
            let b = self.editor.buffer();
            fresh.sync(b.line_count(), |i| b.line(i));
            *c = fresh;
        }
    }

    /// Run an editor command and keep the highlight cache in step (undo/redo reset it).
    pub fn run(&mut self, cmd: Cmd, now: u64) -> Outcome {
        let synced = self.hl_rev == Some(self.editor.rev());
        let n0 = self.editor.buffer().line_count();
        let (a, b) = self.editor.sel().ordered();
        let full = matches!(cmd, Cmd::Undo | Cmd::Redo);
        let out = self.editor.command(cmd, now);
        if out.changed.text && synced && !full {
            self.splice_hl(n0, a.line, b.line);
        }
        out
    }

    /// [`Editor::replace_range`] that keeps the highlight cache in step.
    pub fn replace_range(&mut self, a: Pos, b: Pos, text: &str, now: u64) -> Outcome {
        let synced = self.hl_rev == Some(self.editor.rev());
        let buf = self.editor.buffer();
        let n0 = buf.line_count();
        let (a, b) = (buf.clamp(a), buf.clamp(b));
        let out = self.editor.replace_range(a, b, text, now);
        if out.changed.text && synced {
            self.splice_hl(n0, a.line.min(b.line), a.line.max(b.line));
        }
        out
    }

    /// Relex after one edit of lines `first..=last` (of `n0` lines before it): same line count
    /// relexes those lines, otherwise the affected region is spliced.
    fn splice_hl(&mut self, n0: usize, first: usize, last: usize) {
        let Some(c) = &mut self.hl else { return };
        let buf = self.editor.buffer();
        let n1 = buf.line_count();
        let lo = first.saturating_sub(1);
        let hi = (last.max(self.editor.sel().head.line).max(first) + 1).min(n0 - 1);
        if n1 == n0 {
            for l in lo..=hi {
                c.edit(l);
            }
        } else {
            let removed = hi - lo + 1;
            let inserted = (removed + n1).saturating_sub(n0);
            c.splice(lo, removed, inserted);
        }
        c.sync(n1, |i| buf.line(i));
        self.hl_rev = Some(self.editor.rev());
    }

    pub fn dirty(&self) -> bool {
        self.editor.is_dirty()
    }

    /// [`Buf::overwrite`], unless the file changed or went away since it was read.
    pub fn save(&mut self) -> io::Result<()> {
        let now = stamp(&self.path);
        if now != self.disk {
            let what = if now.is_some() { "changed" } else { "deleted" };
            return Err(io::Error::other(format!(
                "{what} on disk, :w! to overwrite"
            )));
        }
        self.overwrite()
    }

    /// Write via temp file + rename, keeping the mode; marks the editor saved.
    pub fn overwrite(&mut self) -> io::Result<()> {
        let target = fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        let name = target
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let tmp = target.with_file_name(format!(".{name}.vv{}", std::process::id()));
        let text = self.editor.buffer().text_for_save();
        let perms = fs::metadata(&target).ok().map(|m| m.permissions());
        let mut f = match create_tmp(&tmp) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let _ = fs::remove_file(&tmp);
                create_tmp(&tmp)?
            }
            r => r?,
        };
        // Mode first (the temp starts private), then the data.
        let written = match perms.or_else(default_perms) {
            Some(p) => fs::set_permissions(&tmp, p),
            None => Ok(()),
        }
        .and_then(|()| f.write_all(text.as_bytes()))
        .and_then(|()| f.flush());
        drop(f);
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        self.editor.mark_saved();
        self.disk = stamp(&self.path);
        self.stale = false;
        self.warned = false;
        Ok(())
    }
}

pub(super) fn create_tmp(p: &Path) -> io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(p)
}

/// Permissions for a file that does not exist yet: the usual 0644 (None off unix).
fn default_perms() -> Option<fs::Permissions> {
    #[cfg(unix)]
    {
        Some(std::os::unix::fs::PermissionsExt::from_mode(0o644))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_range_keeps_the_highlight_cache_in_step() {
        let dir = std::env::temp_dir().join(format!("vv-buf-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rs");
        fs::write(&path, "fn a() {}\nlet x = 1;\nlet y = \"s\";\n").unwrap();
        let (mut b, _) = Buf::open(&path).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        b.sync_hl();
        let edits = [
            (Pos::new(1, 0), Pos::new(1, 0), "/*\n\n\n"),
            (Pos::new(1, 0), Pos::new(4, 0), ""),
            (Pos::new(0, 0), Pos::new(2, 3), "// c\n\"o\npen"),
        ];
        for (a, z, text) in edits {
            b.replace_range(a, z, text, 0);
            assert_eq!(b.hl_rev, Some(b.editor.rev()), "incremental");
            let lines = b.editor.buffer().lines().to_vec();
            let mut fresh = hl::Cache::new(b.hl.as_ref().unwrap().lang());
            fresh.sync(lines.len(), |i| &lines[i]);
            let c = b.hl.as_mut().unwrap();
            for (i, l) in lines.iter().enumerate() {
                assert_eq!(c.spans(i, l), fresh.spans(i, l), "line {i} after {text:?}");
            }
        }
    }
}
