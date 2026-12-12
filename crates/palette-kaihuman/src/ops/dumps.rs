//! Braindumps (`kh dump`): the texts of `.kh/braindumps/<id>.md`, promotion to an idea.
//! Owner: C2.

use serde_json::{Value, json};

use super::kb::read_text;
use super::{Ctx, Outcome};
use crate::braindump::editor::idea_title_of;
use crate::error::KhError;
use crate::formats::braindumps::{
    BraindumpId, braindump_created_at, braindump_id_of, braindump_path, braindump_title,
};
use crate::formats::ideas::{IdeaEdit, NewIdea, new_idea};
use crate::store::{Base, Change};

fn id_arg(id: &str) -> Result<BraindumpId, KhError> {
    BraindumpId::new(id)
        .ok_or_else(|| KhError::Usage(format!("{id:?} is not a braindump id (digits only)")))
}

fn text_of(cx: &Ctx, id: &BraindumpId) -> Result<String, KhError> {
    read_text(cx.store, &braindump_path(id))?
        .ok_or_else(|| KhError::NotFound(format!("no braindump {}", id.as_str())))
}

/// `kh dump list`: newest first.
pub fn list(cx: &Ctx) -> Result<Vec<Value>, KhError> {
    let mut out = Vec::new();
    for e in cx.store.tree()? {
        let Some(id) = braindump_id_of(&e.path) else {
            continue;
        };
        let text = read_text(cx.store, &e.path)?.unwrap_or_default();
        out.push((
            braindump_created_at(&id),
            json!({
                "kind": "dump",
                "path": e.path,
                "id": id.as_str(),
                "created": braindump_created_at(&id),
                "title": braindump_title(&text),
                "lines": text.lines().count(),
            }),
        ));
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.0));
    Ok(out.into_iter().map(|(_, v)| v).collect())
}

/// `kh dump show <id>`.
pub fn show(cx: &Ctx, id: &str) -> Result<Value, KhError> {
    let id = id_arg(id)?;
    let text = text_of(cx, &id)?;
    Ok(json!({
        "kind": "dump",
        "path": braindump_path(&id),
        "id": id.as_str(),
        "created": braindump_created_at(&id),
        "title": braindump_title(&text),
        "text": text,
    }))
}

/// `kh dump new`: the id is the time in ms; the file is created, never overwritten.
pub fn new(cx: &Ctx, text: &str) -> Result<Outcome, KhError> {
    if text.trim().is_empty() {
        return Err(KhError::Usage("the braindump is empty".into()));
    }
    let id = id_arg(&cx.now.timestamp().as_millisecond().to_string())?;
    let path = braindump_path(&id);
    let body = format!("{}\n", text.trim_end());
    let msg = cx.message(format!("kh: dump new {}", id.as_str()));
    let c = cx
        .store
        .commit(&[Change::put(&path, body, Base::Absent)], &msg)?;
    Ok(Outcome::new("dump.new")
        .committed(&c)
        .path(&path)
        .id(id.as_str()))
}

/// `kh dump rm <id>`.
pub fn rm(cx: &Ctx, id: &str) -> Result<Outcome, KhError> {
    let id = id_arg(id)?;
    let path = braindump_path(&id);
    let file = cx
        .store
        .read(&path)?
        .ok_or_else(|| KhError::NotFound(format!("no braindump {}", id.as_str())))?;
    let msg = cx.message(format!("kh: dump rm {}", id.as_str()));
    let c = cx
        .store
        .commit(&[Change::delete(&path, Base::Sha(file.sha))], &msg)?;
    Ok(Outcome::new("dump.rm")
        .committed(&c)
        .path(&path)
        .id(id.as_str()))
}

/// `kh dump promote <id>`: a new idea titled by the first line, the whole text as its
/// braindump (the dump stays).
pub fn promote(cx: &Ctx, id: &str, by: &str) -> Result<Outcome, KhError> {
    let id = id_arg(id)?;
    let text = text_of(cx, &id)?;
    let title = idea_title_of(&text);
    if title.is_empty() {
        return Err(KhError::Invalid(
            "the braindump has no first line to title the idea".into(),
        ));
    }
    let file = new_idea(
        &NewIdea {
            title,
            braindump: Some(text),
            note: Some("Promoted from a braindump.".into()),
            ..NewIdea::default()
        },
        &IdeaEdit {
            now: cx.now.clone(),
            author: by.to_string(),
        },
    )
    .map_err(|e| KhError::Invalid(e.to_string()))?;
    if cx.store.read(&file.path)?.is_some() {
        return Err(KhError::Conflict(format!("{} already exists", file.path)));
    }
    let msg = cx.message(format!("kh: dump promote {}", id.as_str()));
    let c = cx.store.commit(
        &[Change::put(&file.path, file.content.clone(), Base::Absent)],
        &msg,
    )?;
    Ok(Outcome::new("dump.promote")
        .committed(&c)
        .path(&file.path)
        .id(file.slug.as_str())
        .with("dump", id.as_str()))
}
