//! What the page can ask for: everything, one change, taking it back, the file in the editor.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Map, Value as Json, json};

use super::docs::{self, COSPACE, Doc, Edit, Kind, No, Places};
use crate::cmd::palette;

/// So many changes can be taken back.
const UNDO: usize = 100;

pub struct Session {
    pub places: Places,
    undo: Vec<Undo>,
    next: u64,
}

/// A change that is saved.
pub struct Done {
    pub undo: u64,
    pub file: String,
    pub note: &'static str,
}

struct Undo {
    id: u64,
    doc: String,
    path: PathBuf,
    /// `None`: there was no file.
    before: Option<String>,
    after: String,
}

impl Session {
    pub fn new(places: Places) -> Session {
        Session {
            places,
            undo: Vec::new(),
            next: 1,
        }
    }

    pub fn all(&self) -> Json {
        let all = docs::load(&self.places);
        let docs: Map<String, Json> = all
            .docs
            .iter()
            .map(|d| (d.id.clone(), self.doc(d)))
            .collect();
        json!({
            "groups": all.groups,
            "docs": docs,
            "actions": all.cospace["actions"],
            "keys": all.cospace["keys"],
            "suggest": {
                "modules": all.cospace["suggest"]["modules"],
                "widgets": all.cospace["suggest"]["widgets"],
                "themes": palette::theme::names(),
            },
            "notice": all.notice,
            "colors": self.colors(),
        })
    }

    /// What the names of colors (`accent`, `red`) mean in the theme of cospace that is in use.
    fn colors(&self) -> Json {
        let file = self.places.state.join("cospace/theme/colors.json");
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let mut all: Json = serde_json::from_str(&text).unwrap_or_default();
        all.get_mut("colors").map_or(Json::Null, Json::take)
    }

    fn doc(&self, doc: &Doc) -> Json {
        let merged = doc.merged();
        let files: Vec<Json> = doc
            .layers
            .iter()
            .map(|l| {
                let kind = match l.kind {
                    Kind::Main => "main",
                    Kind::Theme => "theme",
                    Kind::Own => "own",
                    Kind::Profiles => "profiles",
                };
                json!({ "path": self.places.shown(&l.path), "kind": kind, "exists": l.text.is_some(), "error": l.error })
            })
            .collect();
        let under: Map<String, Json> = merged
            .under
            .iter()
            .map(|(path, v)| {
                let last = serde_json::from_str::<Vec<Json>>(path)
                    .ok()
                    .and_then(|p| Some(p.last()?.as_str()?.to_owned()));
                (path.clone(), docs::hidden(&last.unwrap_or_default(), v))
            })
            .collect();
        json!({
            "files": files,
            "value": docs::hidden("", &Json::Object(merged.value)),
            "from": merged.from,
            "under": under,
            "problems": docs::problems(&self.places, doc, None),
            "note": doc.note,
        })
    }

    pub fn edit(&mut self, edit: &Edit) -> Result<Json, No> {
        let done = self.change(edit)?;
        Ok(json!({ "undo": done.undo, "file": done.file, "note": done.note, "all": self.all() }))
    }

    pub fn change(&mut self, edit: &Edit) -> Result<Done, No> {
        let all = docs::load(&self.places);
        let doc = all
            .docs
            .iter()
            .find(|d| d.id == edit.doc)
            .ok_or(No::Changed)?;
        let plan = docs::plan(doc, edit)?;
        let file = &doc.layers[plan.layer];
        let before = docs::problems(&self.places, doc, None);
        let after = docs::problems(&self.places, doc, Some((plan.layer, &plan.text)));
        // With a mistake in there already, a change may be the way out.
        if !after.is_empty() && (before.is_empty() || after.len() > before.len()) {
            let new = after.into_iter().find(|p| !before.contains(p));
            return Err(No::Bad(new.unwrap_or_else(|| "not valid".into())));
        }
        self.write(&file.path, file.text.as_deref(), Some(&plan.text))?;
        self.changed(&doc.id);
        let id = self.next;
        self.next += 1;
        if self.undo.len() == UNDO {
            self.undo.remove(0);
        }
        self.undo.push(Undo {
            id,
            doc: doc.id.clone(),
            path: file.path.clone(),
            before: file.text.clone(),
            after: plan.text,
        });
        Ok(Done {
            undo: id,
            file: self.places.shown(&file.path),
            note: doc.note,
        })
    }

    pub fn undo(&mut self, id: u64) -> Result<Json, No> {
        self.take_back(id)?;
        Ok(json!({ "all": self.all() }))
    }

    pub fn take_back(&mut self, id: u64) -> Result<(), No> {
        let at = self
            .undo
            .iter()
            .position(|u| u.id == id)
            .ok_or(No::Changed)?;
        let one = &self.undo[at];
        self.write(&one.path, Some(&one.after), one.before.as_deref())?;
        self.changed(&one.doc);
        self.undo.remove(at);
        Ok(())
    }

    /// `new`: the text to be, or no file. Only if the file still has `old`.
    fn write(&self, path: &Path, old: Option<&str>, new: Option<&str>) -> Result<(), No> {
        let now = match std::fs::read_to_string(path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(No::Bad(format!("{}: {e}", self.places.shown(path)))),
        };
        if now.as_deref() != old {
            return Err(No::Changed);
        }
        let done = match new {
            Some(text) => save(path, text),
            None => std::fs::remove_file(path),
        };
        done.map_err(|e| No::Bad(format!("cannot save {}: {e}", self.places.shown(path))))
    }

    /// cospace reads its files again when told; the tools of magic do it by themselves or on the next start.
    fn changed(&self, doc: &str) {
        let running = std::env::var_os("XDG_RUNTIME_DIR")
            .is_some_and(|d| Path::new(&d).join("cospace/control.sock").exists());
        if let (COSPACE, true, Some(program)) = (doc, running, &self.places.cospace) {
            run(Command::new(program).args(["ctl", "reload"]));
        }
    }

    /// The file in the text editor.
    pub fn open(&self, doc: &str, file: usize) -> Result<Json, No> {
        let all = docs::load(&self.places);
        let doc = all.docs.iter().find(|d| d.id == doc).ok_or(No::Changed)?;
        let path = &doc.layers.get(file).ok_or(No::Changed)?.path;
        let magic = std::env::current_exe().map_err(|e| No::Bad(e.to_string()))?;
        run(Command::new(magic).args(["edit", "--"]).arg(path));
        Ok(json!({}))
    }
}

/// Without waiting for it.
fn run(command: &mut Command) {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        std::thread::spawn(move || child.wait());
    }
}

/// All or nothing; a link stays a link and the mode stays.
fn save(path: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let dir = real.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(dir)?;
    let mode = std::fs::metadata(&real).map_or(0o644, |m| m.permissions().mode() & 0o777);
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(text.as_bytes())?;
    file.as_file()
        .set_permissions(std::fs::Permissions::from_mode(mode))?;
    file.as_file().sync_all()?;
    file.persist(&real).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn session(dir: &Path) -> Session {
        Session::new(Places {
            home: dir.into(),
            config: dir.join(".config"),
            data: dir.join("data"),
            state: dir.join("state"),
            cospace: None,
        })
    }

    fn edit(doc: &str, path: Json, value: Json, was: Json) -> Edit {
        serde_json::from_value(
            json!({ "doc": doc, "path": path, "op": "set", "value": value, "was": was }),
        )
        .unwrap()
    }

    #[test]
    fn names_of_colors_are_those_of_the_theme() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(session(dir.path()).all()["colors"], Json::Null);
        let theme = dir.path().join("state/cospace/theme");
        std::fs::create_dir_all(&theme).unwrap();
        let file = r##"{"theme":"ink","colors":{"accent":"#49a6fe"}}"##;
        std::fs::write(theme.join("colors.json"), file).unwrap();
        assert_eq!(session(dir.path()).all()["colors"]["accent"], "#49a6fe");
    }

    #[test]
    fn a_change_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".config/magic/shot.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "width = 4 # thin\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut s = session(dir.path());
        let done = s
            .edit(&edit("shot", json!(["width"]), json!(6), json!(4)))
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "width = 6 # thin\n"
        );
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(done["file"], "~/.config/magic/shot.toml");
        assert_eq!(done["all"]["docs"]["shot"]["value"], json!({"width": 6}));
        let id = done["undo"].as_u64().unwrap();
        s.undo(id).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "width = 4 # thin\n"
        );
        assert_eq!(s.undo(id), Err(No::Changed));
    }

    #[test]
    fn a_bad_value_is_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".config/magic/shot.toml");
        let mut s = session(dir.path());
        let bad = s.edit(&edit("shot", json!(["width"]), json!(99), json!(null)));
        assert!(matches!(bad, Err(No::Bad(why)) if why.contains("width")));
        assert!(!file.exists());
        // An old mistake does not block the way out of it.
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "width = 99\nzzz = 1\n").unwrap();
        assert!(
            !s.all()["docs"]["shot"]["problems"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        s.edit(&edit("shot", json!(["width"]), json!(5), json!(99)))
            .unwrap();
        assert!(
            s.edit(&edit("shot", json!(["action"]), json!("x"), json!(null)))
                .is_err()
        );
    }

    #[test]
    fn a_new_file_goes_again_and_a_changed_one_stays() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".config/magic/shot.toml");
        let mut s = session(dir.path());
        let done = s
            .edit(&edit("shot", json!(["width"]), json!(6), json!(null)))
            .unwrap();
        s.undo(done["undo"].as_u64().unwrap()).unwrap();
        assert!(!file.exists());
        let done = s
            .edit(&edit("shot", json!(["width"]), json!(6), json!(null)))
            .unwrap();
        std::fs::write(&file, "width = 7\n").unwrap();
        assert_eq!(s.undo(done["undo"].as_u64().unwrap()), Err(No::Changed));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "width = 7\n");
    }

    #[test]
    fn a_link_stays_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real"), dir.path().join("link"));
        std::fs::write(&real, "a").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        save(&link, "b").unwrap();
        assert!(link.is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "b");
    }
}
