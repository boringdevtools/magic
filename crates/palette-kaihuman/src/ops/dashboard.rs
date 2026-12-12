//! Use cases `dashboard`: dashboards, tiles, recent files and the navbar, all in
//! `<app>/.dashboard.config.json` (kh plan 5.1 and 9.3).

use serde_json::{json, Value};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::business::paths::PROFILE_PATH;
use crate::formats::dashboard::{
    apply_dashboard_edits, check_navbar, dashboard_config_path, default_navbar, new_dashboard_id,
    parse_dashboard_config, read_navbar, recent_files, resolve_dashboards, set_navbar,
    DashboardEdit,
};

fn tree_paths(cx: &Ctx) -> Result<Vec<String>, KhError> {
    Ok(cx.store.tree()?.into_iter().map(|e| e.path).collect())
}

fn config_text(cx: &Ctx, path: &str) -> Result<Option<String>, KhError> {
    cx.store
        .read(path)?
        .map(|f| f.text().map(String::from))
        .transpose()
}

/// The format's messages as typed errors: "no longer" = not found, the rest invalid.
fn edit_error(message: String) -> KhError {
    if message.contains("no longer") {
        KhError::NotFound(message)
    } else {
        KhError::Invalid(message)
    }
}

fn decode(old: Option<&[u8]>) -> Result<Option<String>, KhError> {
    old.map(|b| {
        String::from_utf8(b.to_vec())
            .map_err(|_| KhError::Invalid("the dashboard config is not UTF-8 text".into()))
    })
    .transpose()
}

/// One commit applying `edits` to the config (created when missing).
fn commit_edits(
    cx: &Ctx,
    path: &str,
    action: &str,
    default_message: String,
    edits: Vec<DashboardEdit>,
) -> Result<Outcome, KhError> {
    let commit = cx.store.edit(path, &cx.message(default_message), &|old| {
        let text = decode(old)?;
        apply_dashboard_edits(text.as_deref(), &edits)
            .map(String::into_bytes)
            .map_err(edit_error)
    })?;
    Ok(Outcome::new(action).path(path).committed(&commit))
}

/// A dashboard id from an id or, failing that, a name (any case) that only one dashboard has.
fn resolve_id(text: Option<&str>, key: &str) -> Result<String, KhError> {
    let config = parse_dashboard_config(text);
    if config.dashboards.iter().any(|d| d.id == key) {
        return Ok(key.to_string());
    }
    let named: Vec<_> = config
        .dashboards
        .iter()
        .filter(|d| d.name.to_lowercase() == key.to_lowercase())
        .collect();
    match named.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => Err(KhError::NotFound(format!("{key}: no such dashboard"))),
        _ => Err(KhError::Usage(format!(
            "{key}: several dashboards have this name, use the id"
        ))),
    }
}

struct Loaded {
    path: String,
    text: Option<String>,
    tree: Vec<String>,
}

fn load(cx: &Ctx) -> Result<Loaded, KhError> {
    let tree = tree_paths(cx)?;
    let path = dashboard_config_path(&tree);
    let text = config_text(cx, &path)?;
    Ok(Loaded { path, text, tree })
}

/// One object per dashboard, in order: `kind: dashboard`, `id`, `name`, `index`, `tiles` (paths
/// that exist in the tree; `mobile` leaves out the tiles hidden on mobile).
pub fn list(cx: &Ctx, mobile: bool) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    let config = parse_dashboard_config(l.text.as_deref());
    Ok(resolve_dashboards(&config, &l.tree, mobile)
        .into_iter()
        .enumerate()
        .map(|(i, d)| {
            json!({
                "kind": "dashboard", "path": l.path, "id": d.id, "name": d.name,
                "index": i, "tiles": d.paths,
            })
        })
        .collect())
}

/// Adds a dashboard (id `d<millis>`, never one in use).
pub fn add(cx: &Ctx, name: &str) -> Result<Outcome, KhError> {
    let l = load(cx)?;
    let id = new_dashboard_id(l.text.as_deref(), cx.now.timestamp().as_millisecond());
    let edit = DashboardEdit::AddDashboard {
        id: id.clone(),
        name: name.into(),
    };
    Ok(commit_edits(
        cx,
        &l.path,
        "dash.add",
        format!("kh: dash add {}", name.trim()),
        vec![edit],
    )?
    .id(id)
    .with("name", name.trim()))
}

pub fn rename(cx: &Ctx, dashboard: &str, name: &str) -> Result<Outcome, KhError> {
    let l = load(cx)?;
    let id = resolve_id(l.text.as_deref(), dashboard)?;
    let edit = DashboardEdit::RenameDashboard {
        id: id.clone(),
        name: name.into(),
    };
    Ok(commit_edits(
        cx,
        &l.path,
        "dash.rename",
        format!("kh: dash rename {id}"),
        vec![edit],
    )?
    .id(id)
    .with("name", name.trim()))
}

/// Deletes the dashboard and its tiles' placement (the files stay).
pub fn rm(cx: &Ctx, dashboard: &str) -> Result<Outcome, KhError> {
    let l = load(cx)?;
    let id = resolve_id(l.text.as_deref(), dashboard)?;
    let edit = DashboardEdit::DeleteDashboard { id: id.clone() };
    Ok(commit_edits(
        cx,
        &l.path,
        "dash.rm",
        format!("kh: dash rm {id}"),
        vec![edit],
    )?
    .id(id))
}

/// Moves the dashboard to index `to` (0 = first, clamped to the end).
pub fn mv(cx: &Ctx, dashboard: &str, to: usize) -> Result<Outcome, KhError> {
    let l = load(cx)?;
    let id = resolve_id(l.text.as_deref(), dashboard)?;
    let edit = DashboardEdit::MoveDashboard { id: id.clone(), to };
    Ok(commit_edits(
        cx,
        &l.path,
        "dash.move",
        format!("kh: dash move {id}"),
        vec![edit],
    )?
    .id(id)
    .with("to", to))
}

fn tile_op(
    cx: &Ctx,
    verb: &str,
    dashboard: &str,
    file: &str,
    must_exist: bool,
    make: &dyn Fn(String, String) -> DashboardEdit,
) -> Result<Outcome, KhError> {
    let l = load(cx)?;
    let id = resolve_id(l.text.as_deref(), dashboard)?;
    if must_exist && !l.tree.iter().any(|p| p == file) {
        return Err(KhError::NotFound(format!("{file}: no such file")));
    }
    Ok(commit_edits(
        cx,
        &l.path,
        &format!("dash.tile.{verb}"),
        format!("kh: dash tile {verb} {file}"),
        vec![make(id.clone(), file.to_string())],
    )?
    .id(id)
    .with("file", file))
}

/// Puts `file` (must exist) on the dashboard; already there = no change.
pub fn tile_add(cx: &Ctx, dashboard: &str, file: &str) -> Result<Outcome, KhError> {
    tile_op(cx, "add", dashboard, file, true, &|dashboard, path| {
        DashboardEdit::AddTile { dashboard, path }
    })
}

/// Takes the tile off the dashboard (the file stays).
pub fn tile_rm(cx: &Ctx, dashboard: &str, file: &str) -> Result<Outcome, KhError> {
    tile_op(cx, "rm", dashboard, file, false, &|dashboard, path| {
        DashboardEdit::RemoveTile { dashboard, path }
    })
}

/// Moves the tile to the end of dashboard `to`.
pub fn tile_move(cx: &Ctx, dashboard: &str, file: &str, to: &str) -> Result<Outcome, KhError> {
    let l = load(cx)?;
    let to_id = resolve_id(l.text.as_deref(), to)?;
    let outcome = tile_op(cx, "move", dashboard, file, false, &|dashboard, path| {
        DashboardEdit::MoveTile {
            dashboard,
            path,
            to: to_id.clone(),
        }
    })?;
    Ok(outcome.with("to", to_id.as_str()))
}

/// Hides the tile on mobile (`skipOnMobile`).
pub fn tile_mobile(cx: &Ctx, dashboard: &str, file: &str) -> Result<Outcome, KhError> {
    tile_op(cx, "mobile", dashboard, file, false, &|dashboard, path| {
        DashboardEdit::HideTileOnMobile { dashboard, path }
    })
}

/// Recently opened files (`files.recentlyOpened`, newest first): one object each.
pub fn recent(cx: &Ctx) -> Result<Vec<Value>, KhError> {
    let l = load(cx)?;
    Ok(recent_files(l.text.as_deref())
        .into_iter()
        .map(|p| json!({"kind": "recent", "path": p, "id": p}))
        .collect())
}

/// The navbar: `items`, and `default: true` when the file has no `navbar` key.
pub fn navbar_show(cx: &Ctx) -> Result<Value, KhError> {
    let l = load(cx)?;
    let business = l.tree.iter().any(|p| p == PROFILE_PATH);
    let saved = read_navbar(l.text.as_deref());
    let is_default = saved.is_none();
    Ok(json!({
        "kind": "navbar", "path": l.path, "id": "navbar",
        "items": saved.unwrap_or_else(|| default_navbar(business)),
        "default": is_default,
    }))
}

/// Sets the navbar items (checked against the console's ids).
pub fn navbar_set(cx: &Ctx, ids: &[String]) -> Result<Outcome, KhError> {
    check_navbar(ids).map_err(KhError::Invalid)?;
    let l = load(cx)?;
    let commit = cx
        .store
        .edit(&l.path, &cx.message("kh: navbar set"), &|old| {
            let text = decode(old)?;
            set_navbar(text.as_deref(), ids)
                .map(String::into_bytes)
                .map_err(KhError::Invalid)
        })?;
    Ok(Outcome::new("navbar.set")
        .path(&l.path)
        .committed(&commit)
        .with("items", ids.to_vec()))
}
