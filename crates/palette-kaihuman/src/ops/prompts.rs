//! Prompts library (`kh prompt`): `*.prompts.md` files. Owner: C2.

use serde_json::{Value, json};

use super::kb::read_text;
use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::prompts::{
    Prompt, add_prompt, parse_prompts, remove_prompt, serialize_prompts,
};

pub const SUFFIX: &str = ".prompts.md";
/// Where a prompt goes when the repository has no prompts file yet.
pub const DEFAULT_FILE: &str = "prompts.prompts.md";

/// The files of a library kind (`.prompts.md`, `.commands.md`), by path.
pub(super) fn library_files(cx: &Ctx, suffix: &str) -> Result<Vec<String>, KhError> {
    Ok(cx
        .store
        .tree()?
        .into_iter()
        .map(|e| e.path)
        .filter(|p| p.to_lowercase().ends_with(suffix))
        .collect())
}

/// The file to write: `--file`, else the only one, else `default` when there is none.
pub(super) fn target_file(
    cx: &Ctx,
    suffix: &str,
    file: Option<&str>,
    default: &str,
) -> Result<String, KhError> {
    if let Some(f) = file {
        if !f.to_lowercase().ends_with(suffix) {
            return Err(KhError::Usage(format!("{f}: not a *{suffix} file")));
        }
        return Ok(f.to_string());
    }
    let mut files = library_files(cx, suffix)?;
    match files.len() {
        0 => Ok(default.to_string()),
        1 => Ok(files.remove(0)),
        _ => Err(KhError::Usage(format!(
            "several files ({}): pass --file",
            files.join(", ")
        ))),
    }
}

fn scoped(cx: &Ctx, suffix: &str, file: Option<&str>) -> Result<Vec<String>, KhError> {
    match file {
        Some(f) => Ok(vec![f.to_string()]),
        None => library_files(cx, suffix),
    }
}

fn item(path: &str, p: &Prompt) -> Value {
    json!({"kind": "prompt", "path": path, "id": p.title, "title": p.title, "tags": p.tags, "body": p.body})
}

/// `kh prompt list [--tag] [--file]`.
pub fn list(cx: &Ctx, tag: Option<&str>, file: Option<&str>) -> Result<Vec<Value>, KhError> {
    let mut out = Vec::new();
    for path in scoped(cx, SUFFIX, file)? {
        let text = read_text(cx.store, &path)?.unwrap_or_default();
        for p in parse_prompts(&text) {
            if tag.is_none_or(|t| p.tags.iter().any(|x| x.eq_ignore_ascii_case(t))) {
                out.push(item(&path, &p));
            }
        }
    }
    Ok(out)
}

/// `kh prompt show <title>`: exact title first, then case-insensitive.
pub fn show(cx: &Ctx, title: &str, file: Option<&str>) -> Result<Value, KhError> {
    let want = title.trim();
    let all = list(cx, None, file)?;
    all.iter()
        .find(|v| v["title"] == want)
        .or_else(|| {
            all.iter().find(|v| {
                v["title"]
                    .as_str()
                    .is_some_and(|t| t.eq_ignore_ascii_case(want))
            })
        })
        .cloned()
        .ok_or_else(|| KhError::NotFound(format!("no prompt titled {title:?}")))
}

/// `kh prompt add`.
pub fn add(
    cx: &Ctx,
    title: &str,
    tags: &[String],
    body: &str,
    file: Option<&str>,
) -> Result<Outcome, KhError> {
    if title.trim().is_empty() {
        return Err(KhError::Usage("the prompt needs a title".into()));
    }
    if body.trim().is_empty() {
        return Err(KhError::Usage("the prompt body is empty".into()));
    }
    let path = target_file(cx, SUFFIX, file, DEFAULT_FILE)?;
    let c = cx.store.edit(
        &path,
        &cx.message(format!("kh: prompt add {}", title.trim())),
        &|old| {
            let old = std::str::from_utf8(old.unwrap_or_default())
                .map_err(|_| KhError::Invalid(format!("{path} is not UTF-8 text")))?;
            let prompts = parse_prompts(old);
            let added = add_prompt(&prompts, title, tags, body);
            let new_title = &added[added.len() - 1].title;
            if prompts
                .iter()
                .any(|p| p.title.eq_ignore_ascii_case(new_title))
            {
                return Err(KhError::Conflict(format!(
                    "a prompt titled {new_title:?} exists already"
                )));
            }
            Ok(serialize_prompts(&added).into_bytes())
        },
    )?;
    Ok(Outcome::new("prompt.add")
        .committed(&c)
        .path(&path)
        .id(title.trim()))
}

/// `kh prompt rm <title>`.
pub fn rm(cx: &Ctx, title: &str, file: Option<&str>) -> Result<Outcome, KhError> {
    let found = show(cx, title, file)?;
    let path = found["path"].as_str().unwrap_or_default().to_string();
    let real = found["title"].as_str().unwrap_or(title).to_string();
    let c = cx.store.edit(
        &path,
        &cx.message(format!("kh: prompt rm {real}")),
        &|old| {
            let old = std::str::from_utf8(old.unwrap_or_default())
                .map_err(|_| KhError::Invalid(format!("{path} is not UTF-8 text")))?;
            let next = remove_prompt(&parse_prompts(old), &real)
                .ok_or_else(|| KhError::NotFound(format!("no prompt titled {real:?}")))?;
            Ok(serialize_prompts(&next).into_bytes())
        },
    )?;
    Ok(Outcome::new("prompt.rm").committed(&c).path(&path).id(real))
}
