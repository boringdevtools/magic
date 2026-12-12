//! Use cases `settings`: the repo's `.kh/command-palette.settings.json` (engines, assistants,
//! tools): show, check and add / remove / move of entries.

use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::settings::{
    LinkList, LinkParam, PALETTE_SETTINGS_PATH, PaletteToolSetting, RepoPaletteSettings,
    SearchEngineSetting, add_link, add_tool, move_link, move_tool, palette_settings_problems,
    read_palette_settings, remove_link, remove_tool, serialize_palette_settings_over,
};

fn current(cx: &Ctx) -> Result<(Option<String>, RepoPaletteSettings, Option<String>), KhError> {
    let text = cx
        .store
        .read(PALETTE_SETTINGS_PATH)?
        .map(|f| f.text().map(String::from))
        .transpose()?;
    let (settings, error) = read_palette_settings(text.as_deref());
    Ok((text, settings, error))
}

/// The settings as the file has them (`null` = the file has no such list), plus `problems`.
pub fn show(cx: &Ctx) -> Result<Value, KhError> {
    let (text, settings, error) = current(cx)?;
    Ok(json!({
        "kind": "palette_settings", "path": PALETTE_SETTINGS_PATH, "id": "palette-settings",
        "exists": text.is_some(),
        "error": error,
        "searchEngines": settings.search_engines,
        "assistants": settings.assistants,
        "tools": settings.tools,
        "problems": palette_settings_problems(&settings),
    }))
}

/// Same object as [`show`] reduced to `ok`, `problems` and `error`; the caller turns a non-ok
/// answer into exit 6.
pub fn check(cx: &Ctx) -> Result<Value, KhError> {
    let (_, settings, error) = current(cx)?;
    let mut problems = palette_settings_problems(&settings);
    problems.extend(error.clone());
    Ok(json!({
        "kind": "palette_settings_check", "path": PALETTE_SETTINGS_PATH, "id": "palette-settings",
        "ok": problems.is_empty(),
        "problems": problems,
    }))
}

/// Which list an edit touches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Engine,
    Assistant,
    Tool,
}

impl Section {
    fn noun(self) -> &'static str {
        match self {
            Self::Engine => "engine",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }

    fn list(self) -> Option<LinkList> {
        match self {
            Self::Engine => Some(LinkList::SearchEngines),
            Self::Assistant => Some(LinkList::Assistants),
            Self::Tool => None,
        }
    }
}

/// What an `add` brings: engines and assistants use `name`, `url`, `params`; tools also
/// `prefix` and `description`.
#[derive(Clone, Debug, Default)]
pub struct NewEntry {
    pub prefix: String,
    pub name: String,
    pub description: Option<String>,
    pub url: String,
    pub params: Vec<LinkParam>,
}

/// One change to the file.
pub enum Edit {
    Add(NewEntry),
    /// Engine / assistant: the name; tool: the prefix.
    Rm(String),
    /// Same key as `Rm`, new 0-based index (clamped to the end).
    Move(String, usize),
}

fn apply(section: Section, edit: &Edit, settings: &mut RepoPaletteSettings) -> Result<(), String> {
    match (section.list(), edit) {
        (Some(list), Edit::Add(n)) => add_link(
            settings,
            list,
            SearchEngineSetting {
                name: n.name.clone(),
                url: n.url.clone(),
                params: n.params.clone(),
            },
        ),
        (Some(list), Edit::Rm(name)) => remove_link(settings, list, name).map(|_| ()),
        (Some(list), Edit::Move(name, to)) => move_link(settings, list, name, *to),
        (None, Edit::Add(n)) => add_tool(
            settings,
            PaletteToolSetting {
                prefix: n.prefix.clone(),
                name: n.name.clone(),
                description: n.description.clone(),
                url: n.url.clone(),
                params: n.params.clone(),
            },
        ),
        (None, Edit::Rm(prefix)) => remove_tool(settings, prefix).map(|_| ()),
        (None, Edit::Move(prefix, to)) => move_tool(settings, prefix, *to),
    }
}

/// One commit: reads the file (defaults when missing), applies `edit`, writes it back with the
/// lists the file did not have left out. A file that is not valid JSON is never overwritten.
pub fn edit(cx: &Ctx, section: Section, edit: Edit) -> Result<Outcome, KhError> {
    let (verb, target) = match &edit {
        Edit::Add(n) if section == Section::Tool => ("add", n.prefix.clone()),
        Edit::Add(n) => ("add", n.name.clone()),
        Edit::Rm(k) => ("rm", k.clone()),
        Edit::Move(k, _) => ("move", k.clone()),
    };
    let message = cx.message(format!("kh: settings {} {verb} {target}", section.noun()));
    let commit = cx.store.edit(PALETTE_SETTINGS_PATH, &message, &|old| {
        let text = old
            .map(|b| {
                std::str::from_utf8(b)
                    .map_err(|_| KhError::Invalid("the settings file is not UTF-8 text".into()))
            })
            .transpose()?;
        let (mut settings, error) = read_palette_settings(text);
        if let Some(error) = error {
            return Err(KhError::Invalid(error));
        }
        apply(section, &edit, &mut settings).map_err(|m| {
            if m.starts_with("No ") || m.starts_with("The file has no") {
                KhError::NotFound(m)
            } else {
                KhError::Invalid(m)
            }
        })?;
        Ok(serialize_palette_settings_over(text, &settings).into_bytes())
    })?;
    Ok(Outcome::new(format!("settings.{}.{verb}", section.noun()))
        .path(PALETTE_SETTINGS_PATH)
        .id(target)
        .committed(&commit))
}
