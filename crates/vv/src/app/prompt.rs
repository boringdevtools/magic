//! Tree file-op prompts: new, rename, delete (confirm), copy.

use super::{App, Focus, Overlay, Prompt};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone)]
pub enum Kind {
    #[default]
    Plain,
    New(PathBuf),
    Rename(PathBuf),
    Copy(PathBuf),
    Delete(PathBuf),
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

impl App {
    /// `a` / `r` / `d` / `c` on the selected tree row. Returns true when handled.
    pub(super) fn fileop_key(&mut self, c: char) -> bool {
        let rows = self.tree.rows();
        let row = rows.get(self.tree_sel).cloned();
        let (label, text, kind) = match (c, row) {
            ('a', r) => {
                let dir = match r {
                    Some(r) if r.is_dir => r.path,
                    Some(r) => r
                        .path
                        .parent()
                        .map_or_else(|| self.root.clone(), Path::to_path_buf),
                    None => self.root.clone(),
                };
                (
                    "new (name, trailing / = dir): ".to_string(),
                    String::new(),
                    Kind::New(dir),
                )
            }
            ('r', Some(r)) => ("rename: ".into(), name_of(&r.path), Kind::Rename(r.path)),
            ('c', Some(r)) => ("copy to: ".into(), name_of(&r.path), Kind::Copy(r.path)),
            ('d', Some(r)) => (
                format!("delete {}? (y/N)", name_of(&r.path)),
                String::new(),
                Kind::Delete(r.path),
            ),
            _ => return false,
        };
        self.overlay = Some(Overlay::Prompt(Prompt { label, text, kind }));
        true
    }

    pub(super) fn prompt_key(&mut self, k: KeyEvent) {
        let Some(Overlay::Prompt(p)) = &mut self.overlay else {
            return;
        };
        if let Kind::Delete(path) = &p.kind {
            let path = path.clone();
            self.overlay = None;
            if k.code == KeyCode::Char('y') {
                self.do_delete(&path);
                self.git.refresh();
            }
            return;
        }
        match k.code {
            KeyCode::Esc => self.overlay = None,
            KeyCode::Backspace => {
                p.text.pop();
            }
            KeyCode::Char(c) => p.text.push(c),
            KeyCode::Enter => {
                let p = p.clone();
                self.overlay = None;
                self.submit(p);
                self.git.refresh();
            }
            _ => {}
        }
    }

    fn submit(&mut self, p: Prompt) {
        match p.kind {
            Kind::New(dir) => match self.tree.create(&dir, &p.text) {
                Ok(path) => {
                    self.select(&path);
                    self.msg = format!("created {}", name_of(&path));
                    if path.is_file() {
                        self.open_file(&path);
                        self.focus = Focus::Editor;
                    }
                }
                Err(e) => self.msg = e.to_string(),
            },
            Kind::Rename(from) | Kind::Copy(from) if p.text.trim().is_empty() => {
                let _ = from;
                self.msg = "empty name".into();
            }
            Kind::Rename(from) => {
                let to = from.parent().unwrap_or(&self.root).join(p.text.trim());
                match self.tree.rename(&from, &to) {
                    Ok(to) => {
                        for b in &mut self.bufs {
                            if let Ok(rest) = b.path.strip_prefix(&from) {
                                let np = to.join(rest);
                                b.set_path(np.canonicalize().unwrap_or(np));
                            }
                        }
                        self.select(&to);
                        self.msg = format!("renamed to {}", name_of(&to));
                    }
                    Err(e) => self.msg = e.to_string(),
                }
            }
            Kind::Copy(from) => {
                let to = from.parent().unwrap_or(&self.root).join(p.text.trim());
                match self.tree.copy(&from, &to) {
                    Ok(to) => {
                        self.select(&to);
                        self.msg = format!("copied to {}", name_of(&to));
                    }
                    Err(e) => self.msg = e.to_string(),
                }
            }
            Kind::Delete(_) | Kind::Plain => {}
        }
    }

    fn do_delete(&mut self, path: &Path) {
        if self
            .bufs
            .iter()
            .any(|b| b.path.starts_with(path) && b.dirty())
        {
            self.msg = "unsaved changes in an open buffer: save or discard first".into();
            return;
        }
        match self.tree.delete(path) {
            Ok(()) => {
                let cur_path = self.bufs.get(self.cur).map(|b| b.path.clone());
                self.bufs.retain(|b| !b.path.starts_with(path));
                self.cur = cur_path
                    .and_then(|c| self.bufs.iter().position(|b| b.path == c))
                    .unwrap_or_else(|| self.cur.min(self.bufs.len().saturating_sub(1)));
                if self.bufs.is_empty() {
                    self.focus = Focus::Tree;
                }
                self.reset_modal();
                self.msg = format!("deleted {}", name_of(path));
            }
            Err(e) => self.msg = e.to_string(),
        }
    }

    fn select(&mut self, path: &Path) {
        if let Some(i) = self.tree.rows().iter().position(|r| r.path == path) {
            self.tree_sel = i;
        }
    }
}
