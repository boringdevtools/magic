//! Session (cursor per file, recent files), disk-change checks and the mouse.

use super::{App, Focus, Mode, Overlay, buf};
use palette_edit::Cmd;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const FILE: &str = "session";
const MAX_FILES: usize = 100;
const MAX_RECENT: usize = 20;
const DISK_MS: u64 = 1000;
const WHEEL: usize = 3;

/// Where the last draw put the tree and the editor (zero sized when not shown).
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Hit {
    pub tree: Rect,
    pub editor: Rect,
    /// Buffer tab line.
    pub tabs: Rect,
    /// Output pane (`run.rs`).
    pub output: Rect,
    /// First column after the gutter.
    pub text_x: u16,
}

/// `$XDG_STATE_HOME/magic/vv`, else `~/.local/state/magic/vv`.
pub(crate) fn default_dir(state: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let abs = |v: Option<OsString>| v.map(PathBuf::from).filter(|p| p.is_absolute());
    abs(state)
        .or_else(|| Some(abs(home)?.join(".local/state")))
        .map(|p| p.join("magic/vv"))
}

/// `line\tcol\tpath` per file, most recent first.
struct Entry {
    line: usize,
    col: usize,
    path: PathBuf,
}

fn load(dir: &Path) -> Vec<Entry> {
    let text = fs::read_to_string(dir.join(FILE)).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let mut f = l.splitn(3, '\t');
            Some(Entry {
                line: f.next()?.parse().ok()?,
                col: f.next()?.parse().ok()?,
                path: f.next()?.into(),
            })
        })
        .take(MAX_FILES)
        .collect()
}

fn write(dir: &Path, entries: &[Entry]) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)?;
    let tmp = dir.join(format!(".{FILE}.{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let mut f = buf::create_tmp(&tmp)?;
    let done = entries
        .iter()
        .try_for_each(|e| match e.path.to_str() {
            Some(p) if !p.contains(['\n', '\r']) => {
                writeln!(f, "{}\t{}\t{p}", e.line, e.col)
            }
            _ => Ok(()),
        })
        .and_then(|()| fs::rename(&tmp, dir.join(FILE)));
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

impl App {
    /// Remember cursors and recent files in `dir`. Nothing is read or written without this.
    pub fn enable_session(&mut self, dir: PathBuf) {
        let entries = load(&dir);
        self.recent = entries
            .iter()
            .filter(|e| e.path.is_file())
            .take(MAX_RECENT)
            .map(|e| e.path.clone())
            .collect();
        for b in &mut self.bufs {
            if let Some(e) = entries.iter().find(|e| e.path == b.path) {
                b.editor.set_cursor_chars(e.line, e.col);
            }
        }
        self.session = Some(dir);
    }

    /// A file was just opened: put the cursor back.
    pub(super) fn session_restore(&mut self) {
        let Some(dir) = &self.session else { return };
        let Some(b) = self.bufs.get_mut(self.cur) else {
            return;
        };
        if let Some(e) = load(dir).iter().find(|e| e.path == b.path) {
            b.editor.set_cursor_chars(e.line, e.col);
        }
        let path = b.path.clone();
        self.recent.retain(|p| *p != path);
        self.recent.insert(0, path);
        self.recent.truncate(MAX_RECENT);
    }

    /// Write the cursors of all open buffers, the current one first. Best effort.
    pub(crate) fn session_store(&self) {
        let Some(dir) = &self.session else { return };
        let mut entries = load(dir);
        let others = self.bufs.iter().enumerate().filter(|(i, _)| *i != self.cur);
        for b in others.map(|(_, b)| b).chain(self.current()) {
            let (line, col) = b.editor.cursor_chars();
            entries.retain(|e| e.path != b.path);
            entries.insert(
                0,
                Entry {
                    line,
                    col,
                    path: b.path.clone(),
                },
            );
        }
        entries.truncate(MAX_FILES);
        let _ = write(dir, &entries);
    }

    /// About once a second: reload clean buffers whose file changed, warn for the others.
    pub(super) fn disk_tick(&mut self) -> bool {
        // Git may be half way through a file; the panel looks again when it is done.
        if self.git_mutating() {
            return false;
        }
        let now = self.now();
        if now.saturating_sub(self.last_disk) < DISK_MS {
            return false;
        }
        self.last_disk = now;
        let mut redraw = false;
        for i in 0..self.bufs.len() {
            let b = &mut self.bufs[i];
            let stamp = buf::stamp(&b.path);
            if stamp == b.disk {
                b.warned = false;
                continue;
            }
            let shown = b.path.strip_prefix(&self.root).unwrap_or(&b.path);
            let shown = shown.display().to_string();
            if stamp.is_some()
                && !b.dirty()
                && let Ok((mut new, _)) = buf::Buf::open(&b.path)
            {
                let (line, col) = b.editor.cursor_chars();
                new.editor.set_cursor_chars(line, col);
                new.hscroll = b.hscroll;
                *b = new;
                self.buffer_swapped(i);
                self.msg = format!("reloaded {shown}");
                redraw = true;
            } else if !b.warned {
                b.warned = true;
                let what = if stamp.is_some() {
                    "changed"
                } else {
                    "deleted"
                };
                self.msg = format!("{shown} {what} on disk (:w! to overwrite)");
                redraw = true;
            }
        }
        redraw
    }

    /// Left click places the cursor or picks a tree row; the wheel scrolls.
    pub fn mouse(&mut self, m: MouseEvent) {
        let down = match m.kind {
            MouseEventKind::Down(MouseButton::Left) => None,
            MouseEventKind::ScrollDown => Some(true),
            MouseEventKind::ScrollUp => Some(false),
            _ => return,
        };
        if self.panel_shown() {
            return;
        }
        match self.overlay {
            Some(Overlay::Help(_)) => {
                if let Some(down) = down {
                    let code = if down { KeyCode::Down } else { KeyCode::Up };
                    for _ in 0..WHEEL {
                        self.help_key(KeyEvent::new(code, KeyModifiers::NONE));
                    }
                }
                return;
            }
            Some(_) => return,
            None if self.vim.bar.is_some() => return,
            None => {}
        }
        let at = Position::new(m.column, m.row);
        if self.hit.output.contains(at) {
            return self.output_mouse(down, m.row, WHEEL);
        }
        if down.is_none() {
            self.output_focus(false);
        }
        if self.hit.tabs.contains(at) {
            if down.is_none() {
                self.click_tab(m.column - self.hit.tabs.x);
            }
        } else if self.hit.tree.contains(at) {
            match down {
                Some(down) => self.wheel_tree(down),
                None => self.click_tree(m.row),
            }
        } else if self.hit.editor.contains(at) {
            match down {
                Some(down) => {
                    let n = if down {
                        WHEEL as isize
                    } else {
                        -(WHEEL as isize)
                    };
                    let now = self.now();
                    if let Some(b) = self.current_mut() {
                        b.run(Cmd::Scroll(n), now);
                    }
                }
                None => self.click_editor(at),
            }
        }
    }

    fn click_tab(&mut self, x: u16) {
        let tab = self.tabs(self.hit.tabs.width);
        let Some(t) = tab.iter().find(|t| x >= t.x && x < t.x + t.width) else {
            return;
        };
        let path = self.bufs[t.buf].path.clone();
        self.leader = false;
        self.focus = Focus::Editor;
        if self.current().is_some_and(|b| b.path != path) {
            self.leave_insert();
        }
        self.open_file(&path);
    }

    /// `H` / `L`.
    pub(super) fn cycle_buffer(&mut self, next: bool) {
        let n = self.bufs.len();
        if n < 2 {
            return;
        }
        let i = (self.cur + if next { 1 } else { n - 1 }) % n;
        let path = self.bufs[i].path.clone();
        self.open_file(&path);
    }

    /// `Space x`: a dirty buffer needs it twice.
    pub(super) fn close_buffer(&mut self) {
        let Some(b) = self.current() else {
            self.msg = "no open file".into();
            return;
        };
        let armed = Some((b.path.clone(), b.editor.rev()));
        if b.dirty() && self.close_armed != armed {
            self.close_armed = armed;
            self.msg = "unsaved changes: Space x again to discard".into();
            return;
        }
        self.close_armed = None;
        self.session_store();
        self.bufs.remove(self.cur);
        self.cur = self.cur.min(self.bufs.len().saturating_sub(1));
        self.reset_modal();
        if let Some(path) = self.current().map(|b| b.path.clone()) {
            self.open_file(&path);
        } else {
            self.tree_visible = true;
            self.focus = Focus::Tree;
        }
    }

    fn wheel_tree(&mut self, down: bool) {
        let len = self.tree.rows().len();
        let h = (self.hit.tree.height as usize).saturating_sub(1);
        if h == 0 {
            return;
        }
        self.tree_scroll = if down {
            (self.tree_scroll + WHEEL).min(len.saturating_sub(h))
        } else {
            self.tree_scroll.saturating_sub(WHEEL)
        };
        // The selection stays on screen (the draw would scroll back to it).
        let last = (self.tree_scroll + h).min(len).saturating_sub(1);
        self.tree_sel = self.tree_sel.clamp(self.tree_scroll.min(last), last);
    }

    fn click_tree(&mut self, y: u16) {
        self.leader = false;
        self.leave_insert();
        self.focus = Focus::Tree;
        // Row 0 is the root name.
        let Some(row) = (y - self.hit.tree.y).checked_sub(1) else {
            return;
        };
        let i = self.tree_scroll + row as usize;
        if i < self.tree.rows().len() {
            self.tree_sel = i;
            self.tree_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), false);
        }
    }

    fn click_editor(&mut self, at: Position) {
        if self.bufs.is_empty() {
            return;
        }
        self.leader = false;
        self.focus = Focus::Editor;
        let insert = self.vim.mode == Mode::Insert;
        if insert {
            self.insert_pause();
        } else {
            self.reset_modal();
        }
        let row = (at.y - self.hit.editor.y) as usize;
        let cell = at.x.saturating_sub(self.hit.text_x) as usize;
        let now = self.now();
        let normal = self.vim.mode == Mode::Normal;
        let Some(b) = self.bufs.get_mut(self.cur) else {
            return;
        };
        let cell = cell + b.hscroll;
        b.run(
            Cmd::Click {
                row,
                cell,
                extend: false,
                count: 1,
            },
            now,
        );
        if normal {
            let (mut line, col) = b.editor.cursor_chars();
            let text = b.editor.buffer();
            // Not on the empty line after a final newline, nor past the last character.
            if line > 0 && line + 1 == text.line_count() && text.line(line).is_empty() {
                line -= 1;
            }
            let len = text.line(line).chars().count();
            b.editor
                .set_cursor_chars(line, col.min(len.saturating_sub(1)));
        }
        if insert {
            self.insert_resume();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_dir_prefers_xdg_and_ignores_relative_values() {
        let d =
            |a: Option<&str>, b: Option<&str>| default_dir(a.map(Into::into), b.map(Into::into));
        assert_eq!(d(Some("/s"), Some("/h")), Some("/s/magic/vv".into()));
        assert_eq!(
            d(Some("rel"), Some("/h")),
            Some("/h/.local/state/magic/vv".into())
        );
        assert_eq!(d(None, None), None);
    }
}
