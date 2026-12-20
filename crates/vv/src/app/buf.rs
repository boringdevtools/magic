//! One open file: editor buffer + highlight cache.

use crate::hl;
use palette_edit::{Cmd, Editor, MAX_TEXT, Options, Outcome};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub struct Buf {
    pub path: PathBuf,
    pub editor: Editor,
    pub read_only: bool,
    /// None = no known language.
    pub hl: Option<hl::Cache>,
    hl_rev: Option<u64>,
    /// Text area size last sent to the editor.
    size: (usize, usize),
    /// First visible display cell (horizontal scroll).
    pub hscroll: usize,
}

impl Buf {
    /// Read `path`; binary/non-UTF-8/oversize files become a read-only view.
    /// Returns the buffer and an optional note for the status line.
    pub fn open(path: &Path) -> io::Result<(Buf, Option<String>)> {
        let len = fs::metadata(path)?.len() as usize;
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
        let lang = hl::Lang::from_path(path)
            .or_else(|| hl::Lang::from_first_line(text.lines().next().unwrap_or("")))
            .filter(|_| !read_only || note == Some("not UTF-8"));
        let opts = Options {
            wrap: false,
            read_only,
            ..Options::default()
        };
        let buf = Buf {
            path: path.to_path_buf(),
            editor: Editor::new(&text, opts),
            read_only,
            hl: lang.map(hl::Cache::new),
            hl_rev: None,
            size: (80, 24),
            hscroll: 0,
        };
        Ok((buf, note.map(|n| format!("read-only: {n}"))))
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

    /// Run an editor command and keep the highlight cache in step: single-line edits
    /// relex one line, line-count changes splice the affected region, undo/redo reset.
    pub fn run(&mut self, cmd: Cmd, now: u64) -> Outcome {
        let synced = self.hl_rev == Some(self.editor.rev());
        let n0 = self.editor.buffer().line_count();
        let (a, b) = self.editor.sel().ordered();
        let full = matches!(cmd, Cmd::Undo | Cmd::Redo);
        let out = self.editor.command(cmd, now);
        if out.changed.text
            && synced
            && !full
            && let Some(c) = &mut self.hl
        {
            {
                let buf = self.editor.buffer();
                let n1 = buf.line_count();
                let lo = a.line.saturating_sub(1);
                let hi = (b.line.max(self.editor.sel().head.line).max(a.line) + 1).min(n0 - 1);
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
        }
        out
    }

    pub fn dirty(&self) -> bool {
        self.editor.is_dirty()
    }

    /// Write via temp file + rename, keeping the mode; marks the editor saved.
    pub fn save(&mut self) -> io::Result<()> {
        let target = fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        let name = target
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let tmp = target.with_file_name(format!(".{name}.vv{}", std::process::id()));
        let text = self.editor.buffer().text_for_save();
        fs::write(&tmp, text)?;
        if let Ok(m) = fs::metadata(&target) {
            let _ = fs::set_permissions(&tmp, m.permissions());
        }
        if let Err(e) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        self.editor.mark_saved();
        Ok(())
    }
}
