//! Todos use cases (`kh todo …`): lists, views, add, update, due, done, move, rm, milestones,
//! stats, overview config. Owner: A2 (docs/plans/kh-cli-plan.md section 5.2).
//!
//! Every todo lives in a `*.todos.md` file anywhere in the repository; `.kh/inbox.todos.md` is the
//! inbox, `.kh/business/**` holds the client lists (scope business, the rest is personal). A todo
//! is addressed by its `::id::`, or `<path>#item-N` when it has none yet. Writes are pure
//! `old text -> new text` closures through `Store::edit` / `edit_many`, so a conflict re-applies
//! them on fresh content; the todo is found again by id (or position) inside the closure.

use std::cell::RefCell;

use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::board_overview::{
    BoardOverviewConfig, Scope, parse_board_overview_config, serialize_board_overview_config,
};
use crate::formats::business::ids::is_slug;
use crate::formats::business::paths::client_dir;
use crate::formats::entries::{Position, TodoEntry, add_todo_entry};
use crate::formats::reschedule::{RescheduleOption, WeekOffset, reschedule_due};
use crate::formats::safe_url::to_safe_url;
use crate::formats::task_board::{
    TaskBoardView, TaskList, TaskRow, TaskSmartView, TaskSort, sort_task_rows, task_list_name,
    task_rows,
};
use crate::formats::todo_board::{DueFilter, matches_board_search, matches_due_filter};
use crate::formats::todo_repeat::{TodoRepeat, format_repeat, parse_repeat};
use crate::formats::todo_views::{TodoView, todo_view_sections};
use crate::formats::todos::{
    DueStatus, Milestone, TODO_COLORS, TodoData, TodoDue, TodoItem, TodoPatch, TodoPriority,
    TodoPrompt, TodoStatus, add_milestone, complete_todo, due_status, format_due, new_todo_id,
    parse_due, parse_todos, remove_milestone, remove_todo, serialize_todos, set_todo_color,
    set_todo_due, uncomplete_todo, update_todo,
};

pub const INBOX: &str = ".kh/inbox.todos.md";
const SUFFIX: &str = ".todos.md";
const BUSINESS: &str = ".kh/business/";
/// Default file of `overview show|set`.
pub const OVERVIEW_FILE: &str = ".kh/overview.board-overview.json";

fn ms(cx: &Ctx) -> i64 {
    cx.now.timestamp().as_millisecond()
}

fn utf8(old: Option<&[u8]>) -> Result<&str, KhError> {
    match old {
        None => Ok(""),
        Some(b) => {
            std::str::from_utf8(b).map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))
        }
    }
}

fn is_todo_file(path: &str) -> bool {
    path.ends_with(SUFFIX) && !path.starts_with(".git/")
}

fn in_scope(path: &str, scope: Scope) -> bool {
    match scope {
        Scope::All => true,
        Scope::Business => path.starts_with(BUSINESS),
        Scope::Personal => !path.starts_with(BUSINESS),
    }
}

/// Display name of a list: file name without `.todos.md`, "Inbox", `client/<slug>` for clients.
pub fn list_name(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(BUSINESS)
        && let Some(slug) = rest
            .strip_prefix("clients/")
            .and_then(|r| r.strip_suffix("/todos.todos.md"))
    {
        return format!("client/{slug}");
    }
    task_list_name(path, INBOX)
}

pub fn parse_scope(s: &str) -> Result<Scope, KhError> {
    match s {
        "all" => Ok(Scope::All),
        "business" => Ok(Scope::Business),
        "personal" => Ok(Scope::Personal),
        other => Err(KhError::Usage(format!(
            "scope {other:?}: use all, business or personal"
        ))),
    }
}

fn usage<T>(m: impl Into<String>) -> Result<T, KhError> {
    Err(KhError::Usage(m.into()))
}

fn parse_status(s: &str) -> Result<TodoStatus, KhError> {
    TodoStatus::from_name(s).ok_or_else(|| {
        KhError::Usage(format!(
            "status {s:?}: use backlog, in-progress, done or rejected"
        ))
    })
}

fn parse_priority(s: &str) -> Result<TodoPriority, KhError> {
    TodoPriority::from_name(s).ok_or_else(|| {
        KhError::Usage(format!(
            "priority {s:?}: use high, super-high or ultra-high"
        ))
    })
}

fn parse_repeat_arg(s: &str) -> Result<TodoRepeat, KhError> {
    parse_repeat(s).ok_or_else(|| {
        KhError::Usage(format!(
            "repeat {s:?}: use daily, weekdays, weekly[:mon,thu], monthly[:15|last], yearly[:MM-DD] or every <N> days|weeks|months|years"
        ))
    })
}

fn parse_due_arg(s: &str) -> Result<TodoDue, KhError> {
    parse_due(s.trim())
        .ok_or_else(|| KhError::Usage(format!("due {s:?}: use YYYY-MM-DD or YYYY-MM-DDTHH:MM")))
}

fn clean_tag(t: &str) -> String {
    t.trim().trim_start_matches('#').to_string()
}

// ─── Loading ─────────────────────────────────────────────────────────────────

struct Loaded {
    path: String,
    data: TodoData,
}

fn todo_paths(cx: &Ctx) -> Result<Vec<String>, KhError> {
    Ok(cx
        .store
        .tree()?
        .into_iter()
        .map(|e| e.path)
        .filter(|p| is_todo_file(p))
        .collect())
}

fn load_one(cx: &Ctx, path: &str) -> Result<Option<Loaded>, KhError> {
    match cx.store.read(path)? {
        None => Ok(None),
        Some(f) => Ok(Some(Loaded {
            path: path.to_string(),
            data: parse_todos(f.text()?),
        })),
    }
}

fn load_all(cx: &Ctx, scope: Scope) -> Result<Vec<Loaded>, KhError> {
    let mut out = Vec::new();
    for p in todo_paths(cx)? {
        if in_scope(&p, scope)
            && let Some(l) = load_one(cx, &p)?
        {
            out.push(l);
        }
    }
    Ok(out)
}

fn task_lists(loaded: &[Loaded]) -> Vec<TaskList> {
    loaded
        .iter()
        .map(|l| TaskList {
            path: l.path.clone(),
            name: list_name(&l.path),
            color: l.data.color.clone(),
            items: l.data.items.clone(),
        })
        .collect()
}

/// A list by path or by name (case-insensitive); the inbox may not exist yet.
fn resolve_list(paths: &[String], name: &str) -> Result<String, KhError> {
    let n = name.trim();
    if let Some(p) = paths.iter().find(|p| p.as_str() == n) {
        return Ok(p.clone());
    }
    let lower = n.to_lowercase();
    let hits: Vec<&String> = paths
        .iter()
        .filter(|p| list_name(p).to_lowercase() == lower)
        .collect();
    match hits.as_slice() {
        [one] => Ok((*one).clone()),
        [] if lower == "inbox" => Ok(INBOX.to_string()),
        [] => Err(KhError::NotFound(format!("no todo list {name:?}"))),
        _ => usage(format!("list {name:?} is ambiguous: pass the file path")),
    }
}

// ─── Items as JSON ───────────────────────────────────────────────────────────

fn ref_id(path: &str, item: &TodoItem) -> String {
    item.todo_id
        .clone()
        .unwrap_or_else(|| format!("{path}#{}", item.id))
}

fn due_state(item: &TodoItem, now_ms: i64) -> Option<&'static str> {
    due_status(item, now_ms).map(|s| match s {
        DueStatus::Overdue => "overdue",
        DueStatus::Today => "today",
        DueStatus::Upcoming => "upcoming",
    })
}

fn item_json(path: &str, item: &TodoItem, now_ms: i64) -> Value {
    json!({
        "kind": "todo",
        "id": ref_id(path, item),
        "path": path,
        "list": list_name(path),
        "text": item.text,
        "status": item.status.name(),
        "tags": item.tags,
        "priority": item.priority.map(TodoPriority::as_str),
        "due": format_due(item.due_date.as_deref(), item.due_time.as_deref()),
        "due_state": due_state(item, now_ms),
        "repeat": item.repeat.as_ref().map(format_repeat),
        "milestone": item.milestone_id,
        "done_log": item.done_log,
        "created": item.created_at,
        "updated": item.updated_at,
        "note": item.prompt.as_ref().map(|p| p.lines.join("\n")),
    })
}

fn with_state(o: Outcome, item: &TodoItem) -> Outcome {
    o.with("text", item.text.clone())
        .with("status", item.status.name())
        .with(
            "due",
            format_due(item.due_date.as_deref(), item.due_time.as_deref())
                .map_or(Value::Null, Value::from),
        )
}

// ─── Finding one todo ────────────────────────────────────────────────────────

/// Where a todo is: enough to find it again in fresh content.
#[derive(Clone, Debug)]
struct Target {
    path: String,
    todo_id: Option<String>,
    index: usize,
}

struct Found {
    target: Target,
    item: TodoItem,
    data: TodoData,
}

/// The positional id (`item-N`) of the target in `data`.
fn locate(data: &TodoData, t: &Target) -> Option<usize> {
    match &t.todo_id {
        Some(id) => data
            .items
            .iter()
            .position(|i| i.todo_id.as_deref() == Some(id)),
        None => (t.index < data.items.len()).then_some(t.index),
    }
}

fn found(l: Loaded, index: usize) -> Found {
    let item = l.data.items[index].clone();
    Found {
        target: Target {
            path: l.path,
            todo_id: item.todo_id.clone(),
            index,
        },
        item,
        data: l.data,
    }
}

fn resolve(cx: &Ctx, id: &str) -> Result<Found, KhError> {
    let missing = || KhError::NotFound(format!("no todo {id:?}"));
    if let Some((path, item)) = id.split_once('#') {
        let l = load_one(cx, path)?.ok_or_else(missing)?;
        let index = l.data.items.iter().position(|i| i.id == item);
        return index.map(|n| found(l, n)).ok_or_else(missing);
    }
    let mut hits = Vec::new();
    for p in todo_paths(cx)? {
        if let Some(l) = load_one(cx, &p)?
            && let Some(n) = l
                .data
                .items
                .iter()
                .position(|i| i.todo_id.as_deref() == Some(id))
        {
            hits.push((l, n));
        }
    }
    match hits.len() {
        0 => Err(missing()),
        1 => hits.pop().map(|(l, n)| found(l, n)).ok_or_else(missing),
        _ => Err(KhError::Invalid(format!(
            "todo id {id:?} exists in several files: use <path>#item-N"
        ))),
    }
}

fn short(text: &str) -> String {
    let t: String = text.chars().take(40).collect();
    t.trim().to_string()
}

/// Runs a pure rewrite of one todo's file; `f(data, positional id)` -> new data.
fn mutate(
    cx: &Ctx,
    id: &str,
    action: &str,
    f: &dyn Fn(&TodoData, &str) -> Result<TodoData, KhError>,
) -> Result<(Outcome, TodoItem), KhError> {
    let fd = resolve(cx, id)?;
    let t = fd.target.clone();
    let positional = fd.item.id.clone();
    let after = f(&fd.data, &positional)?;
    let after_item = after
        .items
        .get(fd.target.index)
        .cloned()
        .unwrap_or_else(|| fd.item.clone());
    let msg = cx.message(format!("kh: {action} {}", ref_id(&t.path, &fd.item)));
    let commit = cx.store.edit(&t.path, &msg, &|old| {
        let data = parse_todos(utf8(old)?);
        let n = locate(&data, &t)
            .ok_or_else(|| KhError::NotFound(format!("todo {id:?} is gone from {}", t.path)))?;
        Ok(serialize_todos(&f(&data, &data.items[n].id)?).into_bytes())
    })?;
    let out = Outcome::new(action)
        .path(t.path.clone())
        .id(ref_id(&t.path, &fd.item))
        .committed(&commit);
    Ok((with_state(out, &after_item), after_item))
}

// ─── Reads ───────────────────────────────────────────────────────────────────

/// `kh todo lists`.
pub fn lists(cx: &Ctx, scope: Scope) -> Result<Vec<Value>, KhError> {
    let mut out: Vec<Value> = load_all(cx, scope)?
        .iter()
        .map(|l| {
            json!({
                "kind": "list",
                "path": l.path,
                "name": list_name(&l.path),
                "color": l.data.color,
                "open": l.data.items.iter().filter(|i| i.status.is_open()).count(),
                "total": l.data.items.len(),
                "scope": if l.path.starts_with(BUSINESS) { "business" } else { "personal" },
            })
        })
        .collect();
    out.sort_by_key(|v| v["name"].as_str().unwrap_or("").to_lowercase());
    Ok(out)
}

#[derive(Clone, Debug, Default)]
pub struct ListQuery {
    pub list: Option<String>,
    /// today, tomorrow, week, inbox, done, all.
    pub view: Option<String>,
    pub status: Option<String>,
    /// all, overdue, today, has-due.
    pub due: Option<String>,
    pub tag: Option<String>,
    pub scope: Option<String>,
    /// due (default), list, newest, priority.
    pub sort: Option<String>,
    pub limit: Option<usize>,
}

/// `kh todo list`.
pub fn list(cx: &Ctx, q: &ListQuery) -> Result<Vec<Value>, KhError> {
    let now = ms(cx);
    let scope = q.scope.as_deref().map_or(Ok(Scope::All), parse_scope)?;
    let status = q.status.as_deref().map(parse_status).transpose()?;
    let due = match q.due.as_deref() {
        None => None,
        Some(d) => Some(DueFilter::from_id(d).ok_or_else(|| {
            KhError::Usage(format!("due {d:?}: use all, overdue, today or has-due"))
        })?),
    };
    let sort = q.sort.as_deref().unwrap_or("due");
    if !["due", "list", "newest", "priority"].contains(&sort) {
        return usage(format!("sort {sort:?}: use due, list, newest or priority"));
    }
    let view = q.view.as_deref();
    if let Some(v) = view
        && !["today", "tomorrow", "week", "inbox", "done", "all"].contains(&v)
    {
        return usage(format!(
            "view {v:?}: use today, tomorrow, week, inbox, done or all"
        ));
    }
    let paths = todo_paths(cx)?;
    let mut loaded = load_all(cx, scope)?;
    if let Some(name) = &q.list
        && !name.eq_ignore_ascii_case("all")
    {
        let path = resolve_list(&paths, name)?;
        loaded.retain(|l| l.path == path);
    }
    let lists = task_lists(&loaded);
    let mut rows: Vec<TaskRow> = match view {
        Some("today") => task_rows(
            &lists,
            &TaskBoardView::Smart(TaskSmartView::Today),
            INBOX,
            now,
        ),
        Some("week") => task_rows(
            &lists,
            &TaskBoardView::Smart(TaskSmartView::Week),
            INBOX,
            now,
        ),
        Some("inbox") => task_rows(
            &lists,
            &TaskBoardView::Smart(TaskSmartView::Inbox),
            INBOX,
            now,
        ),
        Some("done") => task_rows(
            &lists,
            &TaskBoardView::Smart(TaskSmartView::Completed),
            INBOX,
            now,
        ),
        Some("tomorrow") => lists
            .iter()
            .flat_map(|l| {
                todo_view_sections(&l.items, TodoView::Tomorrow, now)
                    .into_iter()
                    .flat_map(|s| s.items)
                    .map(move |item| TaskRow { item, list: l })
            })
            .collect(),
        _ => lists
            .iter()
            .flat_map(|l| {
                l.items
                    .iter()
                    .filter(|i| view == Some("all") || status.is_some() || i.status.is_open())
                    .cloned()
                    .map(move |item| TaskRow { item, list: l })
            })
            .collect(),
    };
    rows.retain(|r| {
        status.is_none_or(|s| r.item.status == s)
            && due.is_none_or(|d| matches_due_filter(&r.item, d, now))
            && q.tag
                .as_deref()
                .is_none_or(|t| r.item.tags.iter().any(|x| *x == clean_tag(t)))
    });
    let mut rows = match sort {
        "list" => sort_task_rows(&rows, TaskSort::List),
        "newest" => {
            rows.sort_by(|a, b| b.item.created_at.cmp(&a.item.created_at));
            rows
        }
        "priority" => {
            let rank = |r: &TaskRow| r.item.priority.map_or(0, TodoPriority::rank);
            let mut sorted = sort_task_rows(&rows, TaskSort::Due);
            sorted.sort_by_key(|r| std::cmp::Reverse(rank(r)));
            sorted
        }
        _ => sort_task_rows(&rows, TaskSort::Due),
    };
    if let Some(n) = q.limit {
        rows.truncate(n);
    }
    Ok(rows
        .iter()
        .map(|r| item_json(&r.list.path, &r.item, now))
        .collect())
}

/// `kh todo find`: text, tag or milestone contains `term`, any status.
pub fn find(cx: &Ctx, term: &str) -> Result<Vec<Value>, KhError> {
    let now = ms(cx);
    let mut out = Vec::new();
    for l in load_all(cx, Scope::All)? {
        for i in &l.data.items {
            if matches_board_search(i, term) {
                out.push(item_json(&l.path, i, now));
            }
        }
    }
    Ok(out)
}

/// `kh todo show`.
pub fn show(cx: &Ctx, id: &str) -> Result<Value, KhError> {
    let f = resolve(cx, id)?;
    let mut v = item_json(&f.target.path, &f.item, ms(cx));
    if let Some(m) = f
        .item
        .milestone_id
        .as_deref()
        .and_then(|m| f.data.milestones.iter().find(|x| x.id == m))
    {
        v["milestone_name"] = json!(m.name);
        v["milestone_due"] = json!(m.due_date);
    }
    Ok(v)
}

/// `kh todo stats`.
pub fn stats(cx: &Ctx, scope: Scope) -> Result<Value, KhError> {
    let now = ms(cx);
    let loaded = load_all(cx, scope)?;
    let items: Vec<&TodoItem> = loaded.iter().flat_map(|l| l.data.items.iter()).collect();
    let count = |s: TodoStatus| items.iter().filter(|i| i.status == s).count();
    let due = |d: DueStatus| {
        items
            .iter()
            .filter(|i| due_status(i, now) == Some(d))
            .count()
    };
    Ok(json!({
        "kind": "stats",
        "scope": scope.as_str(),
        "lists": loaded.len(),
        "total": items.len(),
        "open": items.iter().filter(|i| i.status.is_open()).count(),
        "backlog": count(TodoStatus::Backlog),
        "in_progress": count(TodoStatus::InProgress),
        "done": count(TodoStatus::Done),
        "rejected": count(TodoStatus::Rejected),
        "overdue": due(DueStatus::Overdue),
        "due_today": due(DueStatus::Today),
        "upcoming": due(DueStatus::Upcoming),
    }))
}

// ─── Lists ───────────────────────────────────────────────────────────────────

fn check_color(c: &str) -> Result<(), KhError> {
    if TODO_COLORS.contains(&c) {
        Ok(())
    } else {
        usage(format!(
            "color {c:?}: use one of {}",
            TODO_COLORS.join(", ")
        ))
    }
}

/// `kh todo list-new`: `.kh/<name>.todos.md`.
pub fn list_new(cx: &Ctx, name: &str, color: Option<&str>) -> Result<Outcome, KhError> {
    let name = name.trim();
    let ok = !name.is_empty()
        && name.len() <= 60
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'));
    if !ok {
        return usage(format!(
            "list name {name:?}: letters, digits, space, - _ . only (max 60)"
        ));
    }
    if let Some(c) = color {
        check_color(c)?;
    }
    let path = format!(".kh/{name}{SUFFIX}");
    let content = serialize_todos(&set_todo_color(&TodoData::default(), color));
    let commit = cx.store.edit(
        &path,
        &cx.message(format!("kh: todo list-new {name}")),
        &|old| match old {
            Some(_) => Err(KhError::Conflict(format!("{path} already exists"))),
            None => Ok(content.clone().into_bytes()),
        },
    )?;
    Ok(Outcome::new("todo.list-new")
        .path(path)
        .with("name", name)
        .committed(&commit))
}

/// `kh todo list-set`: colour (`none` clears).
pub fn list_set(cx: &Ctx, list: &str, color: &str) -> Result<Outcome, KhError> {
    let color = (color != "none").then_some(color);
    if let Some(c) = color {
        check_color(c)?;
    }
    let path = resolve_list(&todo_paths(cx)?, list)?;
    if cx.store.read(&path)?.is_none() {
        return Err(KhError::NotFound(format!("no todo list {list:?}")));
    }
    let commit = cx.store.edit(
        &path,
        &cx.message(format!("kh: todo list-set {}", list_name(&path))),
        &|old| {
            let old = old.ok_or_else(|| KhError::NotFound(format!("{path} is gone")))?;
            let data = parse_todos(utf8(Some(old))?);
            Ok(serialize_todos(&set_todo_color(&data, color)).into_bytes())
        },
    )?;
    Ok(Outcome::new("todo.list-set")
        .path(path.clone())
        .with("color", color.map_or(Value::Null, Value::from))
        .committed(&commit))
}

// ─── Add ─────────────────────────────────────────────────────────────────────

/// One todo to add; the strings are validated by [`add_many`].
#[derive(Clone, Debug, Default)]
pub struct AddInput {
    pub text: String,
    pub list: Option<String>,
    pub client: Option<String>,
    pub due: Option<String>,
    pub tags: Vec<String>,
    pub priority: Option<String>,
    pub repeat: Option<String>,
    pub note: Option<String>,
    pub link: Option<String>,
    pub milestone: Option<String>,
}

impl AddInput {
    /// One NDJSON line of `kh todo add --stdin`: `text` plus any other field by its flag name.
    pub fn from_json(v: &Value) -> Result<Self, KhError> {
        let obj = v
            .as_object()
            .ok_or_else(|| KhError::Usage("each line must be a JSON object".into()))?;
        let s = |k: &str| obj.get(k).and_then(Value::as_str).map(str::to_string);
        let tags = match obj.get("tags") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect(),
            Some(_) => return usage("tags must be an array of strings"),
        };
        Ok(AddInput {
            text: s("text").unwrap_or_default(),
            list: s("list"),
            client: s("client"),
            due: s("due"),
            tags,
            priority: s("priority"),
            repeat: s("repeat"),
            note: s("note"),
            link: s("link"),
            milestone: s("milestone"),
        })
    }
}

struct Prepared {
    path: String,
    entry: TodoEntry,
    priority: Option<TodoPriority>,
    repeat: Option<TodoRepeat>,
    text: String,
}

fn prepare(cx: &Ctx, paths: &[String], a: &AddInput) -> Result<Prepared, KhError> {
    let body = a.text.trim();
    let text = match a.link.as_deref() {
        Some(url) => {
            let safe = to_safe_url(url)
                .ok_or_else(|| KhError::Usage(format!("link {url:?}: not an http(s) URL")))?;
            let label = if body.is_empty() { safe.as_str() } else { body };
            format!("[{label}]({})", safe.as_str())
        }
        None => body.to_string(),
    };
    if text.is_empty() {
        return usage("nothing to add: give the todo text");
    }
    if a.list.is_some() && a.client.is_some() {
        return usage("--list and --client exclude each other");
    }
    let path = match (&a.client, &a.list) {
        (Some(c), _) => {
            if !is_slug(c) {
                return usage(format!("client {c:?}: not a client slug"));
            }
            let dir = client_dir(c);
            if cx.store.read(&format!("{dir}/client.yaml"))?.is_none() {
                return Err(KhError::NotFound(format!("no client {c:?}")));
            }
            format!("{dir}/todos.todos.md")
        }
        (None, Some(l)) => match resolve_list(paths, l) {
            // An exact `*.todos.md` path is its own list, created by the add.
            Err(KhError::NotFound(_)) if l.trim().to_lowercase().ends_with(".todos.md") => {
                l.trim().to_string()
            }
            r => r?,
        },
        (None, None) => INBOX.to_string(),
    };
    Ok(Prepared {
        path,
        priority: a.priority.as_deref().map(parse_priority).transpose()?,
        repeat: a.repeat.as_deref().map(parse_repeat_arg).transpose()?,
        entry: TodoEntry {
            text: text.clone(),
            tags: a.tags.iter().map(|t| clean_tag(t)).collect(),
            milestone_id: a.milestone.clone(),
            prompt: a
                .note
                .as_deref()
                .filter(|n| !n.trim().is_empty())
                .map(|n| TodoPrompt {
                    lines: n.lines().map(str::to_string).collect(),
                    ref_file: None,
                }),
            due: a.due.as_deref().map(parse_due_arg).transpose()?,
            position: Position::End,
        },
        text,
    })
}

/// Adds todos (several lines of `--stdin`: one commit, however many files they touch).
pub fn add_many(cx: &Ctx, inputs: &[AddInput]) -> Result<Outcome, KhError> {
    if inputs.is_empty() {
        return usage("nothing to add");
    }
    let now = ms(cx);
    let paths = todo_paths(cx)?;
    let prepared = inputs
        .iter()
        .map(|a| prepare(cx, &paths, a))
        .collect::<Result<Vec<_>, _>>()?;
    let mut files: Vec<&str> = Vec::new();
    for p in &prepared {
        if !files.contains(&p.path.as_str()) {
            files.push(&p.path);
        }
    }
    let msg = match (inputs, prepared.as_slice()) {
        ([a], [p]) => match &a.client {
            Some(c) => format!("business: todo for {c}"),
            None => format!("kh: todo add \"{}\"", short(&p.text)),
        },
        _ => format!("kh: todo add {} todos", prepared.len()),
    };
    let new_ids: RefCell<Vec<String>> = RefCell::new(Vec::new());
    let commit = cx.store.edit_many(&files, &cx.message(msg), &|read| {
        new_ids.borrow_mut().clear();
        let mut texts: Vec<String> = read
            .iter()
            .map(|f| match f {
                None => Ok(String::new()),
                Some(f) => f.text().map(str::to_string),
            })
            .collect::<Result<_, _>>()?;
        for p in &prepared {
            let at = files.iter().position(|f| *f == p.path).unwrap_or(0);
            let mut text = add_todo_entry(&texts[at], &p.entry, now)
                .map_err(|e| KhError::Invalid(e.to_string()))?;
            let mut data = parse_todos(&text);
            let last = data.items.last().map(|i| (i.id.clone(), i.todo_id.clone()));
            if let Some((item_id, todo_id)) = last {
                if p.priority.is_some() || p.repeat.is_some() {
                    let patch = TodoPatch {
                        priority: p.priority.map(Some),
                        repeat: p.repeat.clone().map(Some),
                        ..TodoPatch::default()
                    };
                    data = update_todo(&data, &item_id, &patch, now);
                    text = serialize_todos(&data);
                }
                new_ids.borrow_mut().extend(todo_id);
            }
            texts[at] = text;
        }
        Ok(files
            .iter()
            .zip(texts)
            .map(|(f, t)| ((*f).to_string(), Some(t.into_bytes())))
            .collect())
    })?;
    let ids = new_ids.into_inner();
    let mut out = Outcome::new("todo.add").committed(&commit);
    if let [id] = ids.as_slice() {
        out = out.id(id.clone());
    }
    if out.path.is_none() {
        out = out.path(prepared[0].path.clone());
    }
    out = out.with("count", prepared.len());
    if prepared.len() == 1 {
        out = out.with("text", prepared[0].text.clone());
    } else {
        out = out.with("ids", ids);
    }
    Ok(out)
}

/// One todo.
pub fn add(cx: &Ctx, input: &AddInput) -> Result<Outcome, KhError> {
    add_many(cx, std::slice::from_ref(input))
}

// ─── Update, due, done, undone ───────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct UpdateInput {
    pub text: Option<String>,
    /// `Some(None)` = clear.
    pub due: Option<Option<String>>,
    pub priority: Option<Option<String>>,
    pub add_tags: Vec<String>,
    pub rm_tags: Vec<String>,
    pub repeat: Option<Option<String>>,
    pub status: Option<String>,
}

pub fn update(cx: &Ctx, id: &str, u: &UpdateInput) -> Result<Outcome, KhError> {
    let text = match &u.text {
        Some(t) if t.trim().is_empty() => return usage("--text must not be empty"),
        Some(t) => Some(t.trim().to_string()),
        None => None,
    };
    let due = match &u.due {
        None => None,
        Some(None) => Some(None),
        Some(Some(d)) => Some(Some(parse_due_arg(d)?)),
    };
    let priority = match &u.priority {
        None => None,
        Some(None) => Some(None),
        Some(Some(p)) => Some(Some(parse_priority(p)?)),
    };
    let repeat = match &u.repeat {
        None => None,
        Some(None) => Some(None),
        Some(Some(r)) => Some(Some(parse_repeat_arg(r)?)),
    };
    let status = u.status.as_deref().map(parse_status).transpose()?;
    let tags_touched = !u.add_tags.is_empty() || !u.rm_tags.is_empty();
    if text.is_none()
        && due.is_none()
        && priority.is_none()
        && repeat.is_none()
        && status.is_none()
        && !tags_touched
    {
        return usage(
            "nothing to update: pass --text, --due, --priority, --add-tag, --repeat or --status",
        );
    }
    let add_tags: Vec<String> = u.add_tags.iter().map(|t| clean_tag(t)).collect();
    let rm_tags: Vec<String> = u.rm_tags.iter().map(|t| clean_tag(t)).collect();
    let now = ms(cx);
    let (o, _) = mutate(cx, id, "todo.update", &|data, item| {
        let old = data
            .items
            .iter()
            .find(|i| i.id == item)
            .map(|i| i.tags.clone())
            .unwrap_or_default();
        let mut tags: Vec<String> = old.into_iter().filter(|t| !rm_tags.contains(t)).collect();
        for t in &add_tags {
            if !t.is_empty() && !tags.contains(t) {
                tags.push(t.clone());
            }
        }
        let patch = TodoPatch {
            text: text.clone(),
            tags: tags_touched.then_some(tags),
            priority,
            milestone_id: None,
            repeat: repeat.clone(),
            due: due.clone(),
            status,
        };
        Ok(update_todo(data, item, &patch, now))
    })?;
    Ok(o)
}

fn preset(when: &str) -> Option<RescheduleOption> {
    Some(match when {
        "today" => RescheduleOption::Today,
        "tomorrow" => RescheduleOption::Tomorrow,
        "sat" | "saturday" => RescheduleOption::Saturday,
        "mon" | "monday" => RescheduleOption::Monday,
        "+2w" => RescheduleOption::Week(WeekOffset::Plus2Weeks),
        "+4w" => RescheduleOption::Week(WeekOffset::Plus4Weeks),
        "+12w" => RescheduleOption::Week(WeekOffset::Plus12Weeks),
        _ => return None,
    })
}

/// `kh todo due <id> today|tomorrow|sat|mon|+2w|+4w|+12w|none|<date>`; a preset keeps the time.
pub fn due(cx: &Ctx, id: &str, when: &str) -> Result<Outcome, KhError> {
    let when = when.trim();
    enum Plan {
        Clear,
        Preset(RescheduleOption),
        Fixed(TodoDue),
    }
    let plan = if when == "none" {
        Plan::Clear
    } else if let Some(p) = preset(when) {
        Plan::Preset(p)
    } else {
        Plan::Fixed(parse_due_arg(when).map_err(|_| {
            KhError::Usage(format!(
                "due {when:?}: use today, tomorrow, sat, mon, +2w, +4w, +12w, none or a date"
            ))
        })?)
    };
    let now = ms(cx);
    let (o, _) = mutate(cx, id, "todo.due", &|data, item| {
        let old = data.items.iter().find(|i| i.id == item);
        let new = match &plan {
            Plan::Clear => None,
            Plan::Preset(p) => Some(reschedule_due(
                old.and_then(|i| i.due_time.as_deref()),
                *p,
                now,
            )),
            Plan::Fixed(d) => Some(d.clone()),
        };
        Ok(set_todo_due(data, item, new.as_ref(), now))
    })?;
    Ok(o)
}

/// `kh todo done`: a recurring todo moves to its next due date.
pub fn done(cx: &Ctx, id: &str) -> Result<Outcome, KhError> {
    let now = ms(cx);
    let (o, _) = mutate(cx, id, "todo.done", &|d, item| {
        Ok(complete_todo(d, item, now))
    })?;
    Ok(o)
}

pub fn undone(cx: &Ctx, id: &str) -> Result<Outcome, KhError> {
    let now = ms(cx);
    let (o, _) = mutate(cx, id, "todo.undone", &|d, item| {
        Ok(uncomplete_todo(d, item, now))
    })?;
    Ok(o)
}

/// `kh todo rm` (the command asks for confirmation first).
pub fn rm(cx: &Ctx, id: &str) -> Result<Outcome, KhError> {
    let (o, _) = mutate(cx, id, "todo.rm", &|d, item| Ok(remove_todo(d, item)))?;
    Ok(o)
}

// ─── Move ────────────────────────────────────────────────────────────────────

fn position_of(data: &TodoData, t: &Target) -> Option<usize> {
    locate(data, t)
}

/// `kh todo move <id> [--to <list>] [--before <id>]`: two files = one commit.
pub fn move_to(
    cx: &Ctx,
    id: &str,
    to: Option<&str>,
    before: Option<&str>,
) -> Result<Outcome, KhError> {
    if to.is_none() && before.is_none() {
        return usage("pass --to <list> and/or --before <id>");
    }
    let src = resolve(cx, id)?;
    let before_found = before.map(|b| resolve(cx, b)).transpose()?;
    if let Some(b) = &before_found
        && b.target.path == src.target.path
        && b.target.todo_id == src.target.todo_id
        && b.target.index == src.target.index
    {
        return usage("cannot move a todo before itself");
    }
    let dst_path = match (to, &before_found) {
        (Some(t), _) => resolve_list(&todo_paths(cx)?, t)?,
        (None, Some(b)) => b.target.path.clone(),
        (None, None) => src.target.path.clone(),
    };
    if let Some(b) = &before_found
        && b.target.path != dst_path
    {
        return usage("--before names a todo in another list than --to");
    }
    let s = src.target.clone();
    let b = before_found.map(|b| b.target);
    let same = s.path == dst_path;
    let paths: Vec<&str> = if same {
        vec![&s.path]
    } else {
        vec![&s.path, &dst_path]
    };
    let msg = cx.message(format!("kh: todo move {}", ref_id(&s.path, &src.item)));
    let commit = cx.store.edit_many(&paths, &msg, &|files| {
        let text = |f: &Option<crate::store::File>| match f {
            None => Ok(String::new()),
            Some(f) => f.text().map(str::to_string),
        };
        let mut from = parse_todos(&text(&files[0])?);
        let n = position_of(&from, &s)
            .ok_or_else(|| KhError::NotFound(format!("todo {id:?} is gone from {}", s.path)))?;
        let mut item = from.items.remove(n);
        let mut to_data = if same {
            None
        } else {
            Some(parse_todos(&text(&files[1])?))
        };
        let dest = to_data.as_mut().unwrap_or(&mut from);
        if !same
            && let Some(m) = &item.milestone_id
            && !dest.milestones.iter().any(|x| &x.id == m)
        {
            item.milestone_id = None;
        }
        let at = match &b {
            Some(t) => position_of(dest, t).ok_or_else(|| {
                KhError::NotFound(format!("todo {:?} is gone from {}", before, t.path))
            })?,
            None => dest.items.len(),
        };
        dest.items.insert(at, item);
        let mut out = vec![(s.path.clone(), Some(serialize_todos(&from).into_bytes()))];
        if let Some(d) = &to_data {
            out.push((dst_path.clone(), Some(serialize_todos(d).into_bytes())));
        }
        Ok(out)
    })?;
    Ok(Outcome::new("todo.move")
        .path(dst_path.clone())
        .id(ref_id(&s.path, &src.item))
        .with("from", s.path.clone())
        .with("to", dst_path)
        .committed(&commit))
}

// ─── Milestones ──────────────────────────────────────────────────────────────

/// `kh todo milestone list [--list]`.
pub fn milestone_list(cx: &Ctx, list: Option<&str>) -> Result<Vec<Value>, KhError> {
    let mut loaded = load_all(cx, Scope::All)?;
    if let Some(name) = list {
        let path = resolve_list(&todo_paths(cx)?, name)?;
        loaded.retain(|l| l.path == path);
    }
    Ok(loaded
        .iter()
        .flat_map(|l| {
            l.data.milestones.iter().map(|m| {
                json!({
                    "kind": "milestone", "list": list_name(&l.path), "path": l.path,
                    "id": m.id, "name": m.name, "due": m.due_date,
                    "open": l.data.items.iter()
                        .filter(|i| i.status.is_open() && i.milestone_id.as_deref() == Some(&m.id))
                        .count(),
                })
            })
        })
        .collect())
}

fn milestone_id_from(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// `kh todo milestone add <list> <name> [--id] [--due]`.
pub fn milestone_add(
    cx: &Ctx,
    list: &str,
    name: &str,
    id: Option<&str>,
    due: Option<&str>,
) -> Result<Outcome, KhError> {
    let name = name.trim();
    let id = id.map_or_else(|| milestone_id_from(name), str::to_string);
    let valid = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if name.is_empty() || !valid {
        return usage("milestone needs a name and an id of letters, digits, - or _");
    }
    let due = due.map(parse_due_arg).transpose()?.map(|d| d.date);
    let path = resolve_list(&todo_paths(cx)?, list)?;
    let m = Milestone {
        id: id.clone(),
        name: name.to_string(),
        due_date: due,
    };
    let commit = cx.store.edit(
        &path,
        &cx.message(format!("kh: todo milestone-add {id}")),
        &|old| {
            let data = parse_todos(utf8(old)?);
            Ok(serialize_todos(&add_milestone(&data, m.clone())).into_bytes())
        },
    )?;
    Ok(Outcome::new("todo.milestone-add")
        .path(path)
        .id(id)
        .committed(&commit))
}

/// `kh todo milestone rm <list> <id>`: items using it lose the reference.
pub fn milestone_rm(cx: &Ctx, list: &str, id: &str) -> Result<Outcome, KhError> {
    let path = resolve_list(&todo_paths(cx)?, list)?;
    let exists = load_one(cx, &path)?.is_some_and(|l| l.data.milestones.iter().any(|m| m.id == id));
    if !exists {
        return Err(KhError::NotFound(format!("no milestone {id:?} in {list}")));
    }
    let commit = cx.store.edit(
        &path,
        &cx.message(format!("kh: todo milestone-rm {id}")),
        &|old| {
            let data = parse_todos(utf8(old)?);
            Ok(serialize_todos(&remove_milestone(&data, id)).into_bytes())
        },
    )?;
    Ok(Outcome::new("todo.milestone-rm")
        .path(path)
        .id(id)
        .committed(&commit))
}

// ─── Overview config ─────────────────────────────────────────────────────────

fn overview_json(path: &str, c: &BoardOverviewConfig) -> Value {
    json!({
        "kind": "overview", "path": path,
        "show_backlog": c.show_backlog, "show_in_progress": c.show_in_progress,
        "show_done": c.show_done, "show_rejected": c.show_rejected,
        "show_overdue": c.show_overdue, "overdue_days": c.overdue_days,
        "min_age_days": c.min_age_days, "scope": c.scope.as_str(),
    })
}

/// `kh todo overview show`: the file's config, defaults when it does not exist.
pub fn overview_show(cx: &Ctx, file: Option<&str>) -> Result<Value, KhError> {
    let path = file.unwrap_or(OVERVIEW_FILE);
    let text = match cx.store.read(path)? {
        Some(f) => f.text()?.to_string(),
        None => String::new(),
    };
    Ok(overview_json(path, &parse_board_overview_config(&text)))
}

#[derive(Clone, Debug, Default)]
pub struct OverviewPatch {
    pub show_backlog: Option<bool>,
    pub show_in_progress: Option<bool>,
    pub show_done: Option<bool>,
    pub show_rejected: Option<bool>,
    pub show_overdue: Option<bool>,
    pub overdue_days: Option<u32>,
    pub min_age_days: Option<u32>,
    pub scope: Option<String>,
}

impl OverviewPatch {
    fn apply(&self, c: &BoardOverviewConfig, scope: Option<Scope>) -> BoardOverviewConfig {
        BoardOverviewConfig {
            show_backlog: self.show_backlog.unwrap_or(c.show_backlog),
            show_in_progress: self.show_in_progress.unwrap_or(c.show_in_progress),
            show_done: self.show_done.unwrap_or(c.show_done),
            show_rejected: self.show_rejected.unwrap_or(c.show_rejected),
            show_overdue: self.show_overdue.unwrap_or(c.show_overdue),
            overdue_days: self.overdue_days.unwrap_or(c.overdue_days),
            min_age_days: self.min_age_days.unwrap_or(c.min_age_days),
            scope: scope.unwrap_or(c.scope),
        }
    }
}

/// `kh todo overview set …`.
pub fn overview_set(
    cx: &Ctx,
    file: Option<&str>,
    patch: &OverviewPatch,
) -> Result<Outcome, KhError> {
    let path = file.unwrap_or(OVERVIEW_FILE);
    let scope = patch.scope.as_deref().map(parse_scope).transpose()?;
    let commit = cx
        .store
        .edit(path, &cx.message("kh: todo overview-set"), &|old| {
            let cfg = parse_board_overview_config(utf8(old)?);
            let mut text = serialize_board_overview_config(&patch.apply(&cfg, scope));
            text.push('\n');
            Ok(text.into_bytes())
        })?;
    Ok(Outcome::new("todo.overview-set")
        .path(path)
        .committed(&commit))
}

// ─── Assign ids ──────────────────────────────────────────────────────────────

/// `kh todo assign-ids`: a `::id::` for every todo without one, in one commit.
pub fn assign_ids(cx: &Ctx) -> Result<Outcome, KhError> {
    let loaded = load_all(cx, Scope::All)?;
    let need: Vec<&Loaded> = loaded
        .iter()
        .filter(|l| l.data.items.iter().any(|i| i.todo_id.is_none()))
        .collect();
    let count = need
        .iter()
        .flat_map(|l| l.data.items.iter())
        .filter(|i| i.todo_id.is_none())
        .count();
    let paths: Vec<&str> = need.iter().map(|l| l.path.as_str()).collect();
    let commit = cx.store.edit_many(
        &paths,
        &cx.message(format!("kh: todo assign-ids ({count})")),
        &|files| {
            files
                .iter()
                .zip(&paths)
                .map(|(f, p)| {
                    let f = f
                        .as_ref()
                        .ok_or_else(|| KhError::NotFound(format!("{p} is gone")))?;
                    let mut data = parse_todos(f.text()?);
                    let mut taken: Vec<String> = data
                        .items
                        .iter()
                        .filter_map(|i| i.todo_id.clone())
                        .collect();
                    for i in data.items.iter_mut().filter(|i| i.todo_id.is_none()) {
                        let mut id = new_todo_id();
                        while taken.contains(&id) {
                            id = new_todo_id();
                        }
                        taken.push(id.clone());
                        i.todo_id = Some(id);
                    }
                    Ok(((*p).to_string(), Some(serialize_todos(&data).into_bytes())))
                })
                .collect()
        },
    )?;
    Ok(Outcome::new("todo.assign-ids")
        .committed(&commit)
        .with("count", count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::mem::MemStore;

    /// 2026-12-12T12:00:00Z (Saturday).
    fn cx(s: &MemStore) -> Ctx<'_> {
        Ctx::new(s, "2026-12-12T12:00:00+00:00[UTC]".parse().unwrap())
    }

    fn mem() -> MemStore {
        let s = MemStore::new();
        s.set(
            INBOX,
            b"- [ ] a #x\n::due:: 2026-12-12 ::id:: aaaaaaa1\n- [ ] b\n::id:: aaaaaaa2\n",
        );
        s.set("w/work.todos.md", b"- [ ] w\n::id:: wwwwwwww\n");
        s
    }

    #[test]
    fn names_and_scopes() {
        assert_eq!(list_name(INBOX), "Inbox");
        assert_eq!(list_name("w/work.todos.md"), "work");
        assert_eq!(
            list_name(".kh/business/clients/acme/todos.todos.md"),
            "client/acme"
        );
        assert!(in_scope(
            ".kh/business/clients/a/todos.todos.md",
            Scope::Business
        ));
        assert!(!in_scope(INBOX, Scope::Business));
        assert!(in_scope(INBOX, Scope::Personal));
    }

    #[test]
    fn resolve_list_by_name_path_and_inbox() {
        let paths = vec!["w/work.todos.md".to_string()];
        assert_eq!(resolve_list(&paths, "WORK").unwrap(), "w/work.todos.md");
        assert_eq!(
            resolve_list(&paths, "w/work.todos.md").unwrap(),
            "w/work.todos.md"
        );
        assert_eq!(resolve_list(&paths, "inbox").unwrap(), INBOX);
        assert!(matches!(
            resolve_list(&paths, "x"),
            Err(KhError::NotFound(_))
        ));
        let two = vec!["a/x.todos.md".to_string(), "b/x.todos.md".to_string()];
        assert!(matches!(resolve_list(&two, "x"), Err(KhError::Usage(_))));
    }

    #[test]
    fn milestone_ids_are_slugged() {
        assert_eq!(milestone_id_from("Launch Day!"), "launch-day");
        assert_eq!(milestone_id_from("  v1 "), "v1");
        assert_eq!(milestone_id_from("!!"), "");
    }

    #[test]
    fn add_input_from_json() {
        let a =
            AddInput::from_json(&json!({"text": "t", "tags": ["a"], "due": "2026-12-24"})).unwrap();
        assert_eq!(
            (a.text.as_str(), a.tags.len(), a.due.as_deref()),
            ("t", 1, Some("2026-12-24"))
        );
        assert!(AddInput::from_json(&json!("x")).is_err());
        assert!(AddInput::from_json(&json!({"text": "t", "tags": "a"})).is_err());
    }

    #[test]
    fn presets_map() {
        assert_eq!(preset("sat"), Some(RescheduleOption::Saturday));
        assert!(preset("+4w").is_some() && preset("later").is_none());
    }

    #[test]
    fn done_and_due_through_the_store() {
        let s = mem();
        let o = done(&cx(&s), "aaaaaaa2").unwrap();
        assert_eq!(o.action, "todo.done");
        assert!(s.text(INBOX).unwrap().contains("- [x] b"));
        let o = due(&cx(&s), "aaaaaaa1", "tomorrow").unwrap();
        assert_eq!(o.data["due"], "2026-12-13");
        assert!(matches!(
            done(&cx(&s), "nope").unwrap_err(),
            KhError::NotFound(_)
        ));
    }

    #[test]
    fn move_is_one_commit_and_before_orders() {
        let s = mem();
        let before = s.commits().len();
        move_to(&cx(&s), "aaaaaaa1", Some("work"), Some("wwwwwwww")).unwrap();
        assert_eq!(s.commits().len(), before + 1);
        let w = s.text("w/work.todos.md").unwrap();
        assert!(w.find("- [ ] a").unwrap() < w.find("- [ ] w").unwrap());
        assert!(!s.text(INBOX).unwrap().contains("- [ ] a"));
        assert!(move_to(&cx(&s), "wwwwwwww", None, Some("wwwwwwww")).is_err());
        assert!(move_to(&cx(&s), "wwwwwwww", None, None).is_err());
    }

    #[test]
    fn edit_reapplies_after_a_foreign_write() {
        let s = mem();
        s.interfere(
            INBOX,
            b"- [ ] a\n::id:: aaaaaaa1\n- [ ] new\n::id:: aaaaaaa9\n",
        );
        done(&cx(&s), "aaaaaaa1").unwrap();
        let t = s.text(INBOX).unwrap();
        assert!(t.contains("- [x] a") && t.contains("- [ ] new"), "{t}");
    }

    #[test]
    fn items_without_an_id_are_addressed_by_position() {
        let s = MemStore::new();
        s.set(INBOX, b"- [ ] a\n- [ ] b\n");
        let v = show(&cx(&s), &format!("{INBOX}#item-1")).unwrap();
        assert_eq!(v["text"], "b");
        let o = assign_ids(&cx(&s)).unwrap();
        assert_eq!(o.data["count"], 2);
        assert_eq!(s.text(INBOX).unwrap().matches("::id::").count(), 2);
    }

    #[test]
    fn add_validates_before_writing() {
        let s = mem();
        let bad = |a: AddInput| add(&cx(&s), &a).unwrap_err();
        assert!(matches!(bad(AddInput::default()), KhError::Usage(_)));
        let t = |f: fn(&mut AddInput)| {
            let mut a = AddInput {
                text: "x".into(),
                ..AddInput::default()
            };
            f(&mut a);
            a
        };
        assert!(matches!(
            bad(t(|a| a.due = Some("soon".into()))),
            KhError::Usage(_)
        ));
        assert!(matches!(
            bad(t(|a| a.priority = Some("p1".into()))),
            KhError::Usage(_)
        ));
        assert!(matches!(
            bad(t(|a| a.repeat = Some("x".into()))),
            KhError::Usage(_)
        ));
        assert!(matches!(
            bad(t(|a| a.link = Some("ftp://x".into()))),
            KhError::Usage(_)
        ));
        assert!(matches!(
            bad(t(|a| a.list = Some("nope".into()))),
            KhError::NotFound(_)
        ));
        assert_eq!(s.commits().len(), 0);
    }

    #[test]
    fn list_filters_and_limit() {
        let s = mem();
        let q = |f: fn(&mut ListQuery)| {
            let mut q = ListQuery::default();
            f(&mut q);
            list(&cx(&s), &q).unwrap()
        };
        assert_eq!(q(|_| {}).len(), 3);
        assert_eq!(q(|q| q.view = Some("today".into())).len(), 1);
        assert_eq!(q(|q| q.tag = Some("#x".into())).len(), 1);
        assert_eq!(q(|q| q.limit = Some(1)).len(), 1);
        assert_eq!(q(|q| q.list = Some("work".into())).len(), 1);
    }

    #[test]
    fn overview_roundtrip() {
        let s = MemStore::new();
        let d = overview_show(&cx(&s), None).unwrap();
        assert_eq!(d["overdue_days"], 7);
        overview_set(
            &cx(&s),
            None,
            &OverviewPatch {
                overdue_days: Some(2),
                scope: Some("personal".into()),
                ..OverviewPatch::default()
            },
        )
        .unwrap();
        let d = overview_show(&cx(&s), None).unwrap();
        assert_eq!(
            (d["overdue_days"].as_u64(), d["scope"].as_str()),
            (Some(2), Some("personal"))
        );
        assert!(
            overview_set(
                &cx(&s),
                None,
                &OverviewPatch {
                    scope: Some("x".into()),
                    ..OverviewPatch::default()
                }
            )
            .is_err()
        );
    }
}
