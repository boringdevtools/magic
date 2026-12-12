//! Commands library (`kh command`): `*.commands.md` files. Prints, never runs. Owner: C2.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::kb::read_text;
use super::prompts::{library_files, target_file};
use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::commands::{
    CommandEntry, add_command, command_parameters, fill_command, parse_commands, remove_command,
};

pub const SUFFIX: &str = ".commands.md";
pub const DEFAULT_FILE: &str = "commands.commands.md";

fn item(path: &str, c: &CommandEntry) -> Value {
    json!({
        "kind": "command", "path": path, "id": c.title, "title": c.title, "tags": c.tags,
        "command": c.command, "note": c.note, "params": command_parameters(&c.command),
    })
}

/// `kh command list [--tag] [--file]`.
pub fn list(cx: &Ctx, tag: Option<&str>, file: Option<&str>) -> Result<Vec<Value>, KhError> {
    let files = match file {
        Some(f) => vec![f.to_string()],
        None => library_files(cx, SUFFIX)?,
    };
    let mut out = Vec::new();
    for path in files {
        let text = read_text(cx.store, &path)?.unwrap_or_default();
        for c in parse_commands(&text) {
            if tag.is_none_or(|t| c.tags.iter().any(|x| x.eq_ignore_ascii_case(t))) {
                out.push(item(&path, &c));
            }
        }
    }
    Ok(out)
}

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
        .ok_or_else(|| KhError::NotFound(format!("no command titled {title:?}")))
}

/// `kh command fill <title> k=v…`: the command with the values put in. A parameter without a
/// value is an error (exit 2), not a half-filled command.
pub fn fill(
    cx: &Ctx,
    title: &str,
    values: &HashMap<String, String>,
    file: Option<&str>,
) -> Result<Value, KhError> {
    let found = show(cx, title, file)?;
    let command = found["command"].as_str().unwrap_or_default().to_string();
    let missing: Vec<String> = command_parameters(&command)
        .into_iter()
        .filter(|p| !values.contains_key(p))
        .collect();
    if !missing.is_empty() {
        return Err(KhError::Usage(format!(
            "missing value for {}: pass {}=<value>",
            missing.join(", "),
            missing[0]
        )));
    }
    let mut v = found;
    v["kind"] = json!("command.fill");
    v["filled"] = json!(fill_command(&command, values));
    Ok(v)
}

/// `kh command add`.
pub fn add(
    cx: &Ctx,
    title: &str,
    tags: &[String],
    command: &str,
    note: &str,
    file: Option<&str>,
) -> Result<Outcome, KhError> {
    if title.trim().is_empty() || command.trim().is_empty() {
        return Err(KhError::Usage(
            "a command needs a title and the command".into(),
        ));
    }
    let path = target_file(cx, SUFFIX, file, DEFAULT_FILE)?;
    let c = cx.store.edit(
        &path,
        &cx.message(format!("kh: command add {}", title.trim())),
        &|old| {
            let old = std::str::from_utf8(old.unwrap_or_default())
                .map_err(|_| KhError::Invalid(format!("{path} is not UTF-8 text")))?;
            if parse_commands(old)
                .iter()
                .any(|c| c.title.eq_ignore_ascii_case(title.trim()))
            {
                return Err(KhError::Conflict(format!(
                    "a command titled {:?} exists already",
                    title.trim()
                )));
            }
            Ok(add_command(old, title, tags, command, note).into_bytes())
        },
    )?;
    Ok(Outcome::new("command.add")
        .committed(&c)
        .path(&path)
        .id(title.trim()))
}

/// `kh command rm <title>`.
pub fn rm(cx: &Ctx, title: &str, file: Option<&str>) -> Result<Outcome, KhError> {
    let found = show(cx, title, file)?;
    let path = found["path"].as_str().unwrap_or_default().to_string();
    let real = found["title"].as_str().unwrap_or(title).to_string();
    let c = cx.store.edit(
        &path,
        &cx.message(format!("kh: command rm {real}")),
        &|old| {
            let old = std::str::from_utf8(old.unwrap_or_default())
                .map_err(|_| KhError::Invalid(format!("{path} is not UTF-8 text")))?;
            remove_command(old, &real)
                .map(String::into_bytes)
                .ok_or_else(|| KhError::NotFound(format!("no command titled {real:?}")))
        },
    )?;
    Ok(Outcome::new("command.rm")
        .committed(&c)
        .path(&path)
        .id(real))
}
