//! `.todos.md` (Todo Widget, format v2: a flat list with inline metadata).
//!
//! Port of REF `formats/todos.ts`, only the closure the palette calls through `addTodoEntry`:
//! parse and serialize (frontmatter with `color` and milestones, `[ ] [>] [x] [-]` markers, `#tags`,
//! `!milestone`, `^priority`, the `::updated:: ::created:: ::due:: ::repeat:: ::done:: ::id::`
//! metadata line, `> prompt` lines), `addTodo`, `moveTodo`, `setTodoDue`, `newTodoId`.
//!
//! Time is injected (`now_ms`, Unix ms) instead of read from the clock.

use jiff::{Timestamp, tz::TimeZone};

use super::todo_repeat::{TodoRepeat, format_repeat, parse_repeat};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoStatus {
    Backlog,
    InProgress,
    Done,
    Rejected,
}

impl TodoStatus {
    pub fn marker(self) -> &'static str {
        match self {
            Self::Backlog => "[ ]",
            Self::InProgress => "[>]",
            Self::Done => "[x]",
            Self::Rejected => "[-]",
        }
    }

    fn from_marker(marker: &str) -> Self {
        match marker {
            ">" => Self::InProgress,
            "x" | "X" => Self::Done,
            "-" => Self::Rejected,
            _ => Self::Backlog,
        }
    }
}

pub const TODO_COLORS: [&str; 10] = [
    "red", "orange", "amber", "lime", "emerald", "teal", "sky", "indigo", "violet", "pink",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoPriority {
    High,
    SuperHigh,
    UltraHigh,
}

impl TodoPriority {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::SuperHigh => "super-high",
            Self::UltraHigh => "ultra-high",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Milestone {
    pub id: String,
    pub name: String,
    /// `YYYY-MM-DD`.
    pub due_date: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TodoPrompt {
    pub lines: Vec<String>,
    /// Path from `ref:...`.
    pub ref_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    /// Positional: `item-<index>`.
    pub id: String,
    pub text: String,
    pub status: TodoStatus,
    pub tags: Vec<String>,
    pub milestone_id: Option<String>,
    pub priority: Option<TodoPriority>,
    pub prompt: Option<TodoPrompt>,
    /// ISO 8601.
    pub created_at: Option<String>,
    /// Unix ms.
    pub updated_at: Option<u64>,
    /// `YYYY-MM-DD`, local.
    pub due_date: Option<String>,
    /// `HH:MM`, local; only set together with `due_date`.
    pub due_time: Option<String>,
    pub repeat: Option<TodoRepeat>,
    /// Local dates a recurring todo was completed on, oldest first.
    pub done_log: Option<Vec<String>>,
    /// Stable `::id::` (8 chars `[0-9a-z]`); absent on todos written before ids existed.
    pub todo_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TodoData {
    pub milestones: Vec<Milestone>,
    pub items: Vec<TodoItem>,
    pub is_legacy_format: bool,
    /// One of [`TODO_COLORS`].
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoDue {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// `HH:MM`.
    pub time: Option<String>,
}

// ─── Small text helpers (JS semantics) ───────────────────────────────────────

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// What `.` can match from the start of `s`: up to the first line terminator.
fn dot_run(s: &str) -> &str {
    s.find(is_terminator).map_or(s, |at| &s[..at])
}

/// Drops exactly `n` leading whitespace characters (`^\s{n}` followed by a non-space).
fn strip_indent(line: &str, n: usize) -> Option<&str> {
    let mut chars = line.chars();
    for _ in 0..n {
        if !chars.next()?.is_whitespace() {
            return None;
        }
    }
    Some(chars.as_str())
}

/// `\s*(.+)` on what follows a key: the (trimmed) value, `None` when nothing follows.
fn value_after(rest: &str) -> Option<&str> {
    let seg = dot_run(rest);
    (!seg.is_empty()).then(|| js_trim(seg))
}

/// Removes every `<sigil>[\w-]+` token; returns the text without them and the names, in order.
pub(super) fn take_tokens(text: &str, sigil: char) -> (String, Vec<String>) {
    let mut out = String::new();
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(sigil) {
        let after = &rest[at + sigil.len_utf8()..];
        let end = after
            .find(|c: char| !(is_word(c) || c == '-'))
            .unwrap_or(after.len());
        if end == 0 {
            out.push_str(&rest[..at + sigil.len_utf8()]);
        } else {
            out.push_str(&rest[..at]);
            names.push(after[..end].to_string());
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    (out, names)
}

/// `(^|\s)\^(super-high|ultra-high|high)(?=\s|$)` replaced by the lead; the last token wins.
fn take_priority(text: &str) -> (String, Option<TodoPriority>) {
    const WORDS: [(&str, TodoPriority); 3] = [
        ("super-high", TodoPriority::SuperHigh),
        ("ultra-high", TodoPriority::UltraHigh),
        ("high", TodoPriority::High),
    ];
    let word_at = |s: &str| {
        WORDS.iter().find_map(|(word, p)| {
            let after = s.strip_prefix(word)?;
            (after.is_empty() || after.starts_with(char::is_whitespace)).then_some((*p, word.len()))
        })
    };
    let mut out = String::new();
    let mut found = None;
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let c = rest.chars().next().unwrap_or(' ');
        // `^` lead only at the very start.
        if i == 0
            && let Some(after_caret) = rest.strip_prefix('^')
            && let Some((p, len)) = word_at(after_caret)
        {
            found = Some(p);
            i += 1 + len;
            continue;
        }
        if c.is_whitespace()
            && let Some(after_caret) = rest[c.len_utf8()..].strip_prefix('^')
            && let Some((p, len)) = word_at(after_caret)
        {
            found = Some(p);
            out.push(c);
            i += c.len_utf8() + 1 + len;
            continue;
        }
        out.push(c);
        i += c.len_utf8();
    }
    (out, found)
}

// ─── Frontmatter ─────────────────────────────────────────────────────────────

fn parse_milestones_yaml(yaml: &str) -> Vec<Milestone> {
    #[derive(Default)]
    struct Partial {
        id: Option<String>,
        name: Option<String>,
        due_date: Option<String>,
    }
    fn flush(current: &mut Option<Partial>, out: &mut Vec<Milestone>) {
        if let Some(Partial {
            id: Some(id),
            name: Some(name),
            due_date,
        }) = current.take()
            && !id.is_empty()
            && !name.is_empty()
        {
            out.push(Milestone { id, name, due_date });
        }
    }
    let mut milestones = Vec::new();
    if !yaml.contains("milestones:") {
        return milestones;
    }
    let mut in_block = false;
    let mut current: Option<Partial> = None;
    for line in yaml.split('\n') {
        if js_trim(line) == "milestones:" {
            in_block = true;
            continue;
        }
        if !in_block {
            continue;
        }
        // `^\s{2}-\s+id:\s*(.+)`
        if let Some(rest) = strip_indent(line, 2).and_then(|r| r.strip_prefix('-')) {
            let spaced = rest.trim_start();
            if spaced.len() < rest.len()
                && let Some(value) = spaced.strip_prefix("id:").and_then(value_after)
            {
                flush(&mut current, &mut milestones);
                current = Some(Partial {
                    id: Some(value.to_string()),
                    ..Partial::default()
                });
                continue;
            }
        }
        if let Some(value) = strip_indent(line, 4)
            .and_then(|r| r.strip_prefix("name:"))
            .and_then(value_after)
            && let Some(cur) = current.as_mut()
        {
            cur.name = Some(value.to_string());
            continue;
        }
        if let Some(value) = strip_indent(line, 4)
            .and_then(|r| r.strip_prefix("dueDate:"))
            .and_then(value_after)
            && let Some(cur) = current.as_mut()
        {
            cur.due_date = Some(value.to_string());
            continue;
        }
        // A non-indented, non-empty line ends the block.
        if !line.is_empty() && !line.starts_with(char::is_whitespace) {
            in_block = false;
        }
    }
    flush(&mut current, &mut milestones);
    milestones
}

/// `^color:\s*(\S+)\s*$` (multiline), the first match, if it names one of [`TODO_COLORS`].
fn parse_color(yaml: &str) -> Option<String> {
    let starts = std::iter::once(0).chain(
        yaml.char_indices()
            .filter(|(_, c)| is_terminator(*c))
            .map(|(i, c)| i + c.len_utf8()),
    );
    for start in starts {
        let Some(rest) = yaml[start..].strip_prefix("color:") else {
            continue;
        };
        let rest = rest.trim_start();
        let tok_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        if tok_end == 0 {
            continue;
        }
        let (token, after) = rest.split_at(tok_end);
        let ws_end = after
            .find(|c: char| !c.is_whitespace())
            .unwrap_or(after.len());
        if ws_end == after.len() || after[..ws_end].chars().any(is_terminator) {
            return TODO_COLORS.contains(&token).then(|| token.to_string());
        }
    }
    None
}

struct Frontmatter<'a> {
    milestones: Vec<Milestone>,
    color: Option<String>,
    remaining: &'a str,
}

fn parse_frontmatter(content: &str) -> Frontmatter<'_> {
    let plain = Frontmatter {
        milestones: Vec::new(),
        color: None,
        remaining: content,
    };
    let Some(after_open) = content.strip_prefix("---") else {
        return plain;
    };
    let Some(close) = after_open.find("\n---") else {
        return plain;
    };
    let yaml = &after_open[..close];
    let remaining = &after_open[close + 4..];
    Frontmatter {
        milestones: parse_milestones_yaml(yaml),
        color: parse_color(yaml),
        remaining: remaining.strip_prefix('\n').unwrap_or(remaining),
    }
}

fn serialize_frontmatter(milestones: &[Milestone], color: Option<&str>) -> String {
    let color = color.filter(|c| !c.is_empty());
    if milestones.is_empty() && color.is_none() {
        return String::new();
    }
    let mut out = String::from("---\n");
    if let Some(color) = color {
        out.push_str(&format!("color: {color}\n"));
    }
    if !milestones.is_empty() {
        out.push_str("milestones:\n");
    }
    for m in milestones {
        out.push_str(&format!("  - id: {}\n    name: {}\n", m.id, m.name));
        if let Some(due) = m.due_date.as_deref().filter(|d| !d.is_empty()) {
            out.push_str(&format!("    dueDate: {due}\n"));
        }
    }
    out.push_str("---\n\n");
    out
}

// ─── Due dates ───────────────────────────────────────────────────────────────

fn all_digits(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit())
}

fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Parse `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM`; anything else (impossible dates too) is `None`.
pub fn parse_due(value: &str) -> Option<TodoDue> {
    let b = value.as_bytes();
    if !(b.len() == 10 || b.len() == 16) || !value.is_ascii() {
        return None;
    }
    let (y, mo, d) = (&value[0..4], &value[5..7], &value[8..10]);
    if !(all_digits(y, 4) && all_digits(mo, 2) && all_digits(d, 2) && b[4] == b'-' && b[7] == b'-')
    {
        return None;
    }
    let (year, month, day): (i32, i32, i32) = (y.parse().ok()?, mo.parse().ok()?, d.parse().ok()?);
    // JS `Date.UTC` maps years 0-99 to 19xx, so the round-trip check rejects them there too.
    if year < 100 || !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let date = value[..10].to_string();
    if b.len() == 10 {
        return Some(TodoDue { date, time: None });
    }
    let (h, m) = (&value[11..13], &value[14..16]);
    if b[10] != b'T' || b[13] != b':' || !all_digits(h, 2) || !all_digits(m, 2) {
        return None;
    }
    if h.parse::<u32>().ok()? > 23 || m.parse::<u32>().ok()? > 59 {
        return None;
    }
    Some(TodoDue {
        date,
        time: Some(format!("{h}:{m}")),
    })
}

/// The stored `::due::` value, `None` when there is no due date.
pub fn format_due(due_date: Option<&str>, due_time: Option<&str>) -> Option<String> {
    let date = due_date.filter(|d| !d.is_empty())?;
    Some(match due_time.filter(|t| !t.is_empty()) {
        Some(time) => format!("{date}T{time}"),
        None => date.to_string(),
    })
}

/// The value after `::name::` up to the next `::` field; empty when absent.
fn meta_field<'a>(line: &'a str, name: &str) -> &'a str {
    let key = format!("::{name}::");
    let Some(at) = line.find(&key) else {
        return "";
    };
    let rest = line[at + key.len()..].trim_start();
    // Lazy `(.*?)` then `\s*(?=::|$)`.
    (0..=rest.len())
        .filter(|k| rest.is_char_boundary(*k))
        .find(|k| {
            let tail = rest[*k..].trim_start();
            tail.is_empty() || tail.starts_with("::")
        })
        .map_or("", |k| &rest[..k])
}

/// `::name::\s*(<capture>)`: the first occurrence followed by a non-empty capture.
fn meta_capture<'a>(line: &'a str, name: &str, digits: bool) -> Option<&'a str> {
    let key = format!("::{name}::");
    let mut from = 0;
    while let Some(at) = line[from..].find(&key) {
        let rest = line[from + at + key.len()..].trim_start();
        let end = if digits {
            rest.find(|c: char| !c.is_ascii_digit())
        } else {
            rest.find(char::is_whitespace)
        }
        .unwrap_or(rest.len());
        if end > 0 {
            return Some(&rest[..end]);
        }
        from += at + key.len();
    }
    None
}

// ─── Parse ───────────────────────────────────────────────────────────────────

/// `^(\s*)([-*])\s+\[([^\]]*)\]\s+(.*)`: the marker and the text of a todo line.
fn split_todo_line(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start().strip_prefix(['-', '*'])?;
    let spaced = rest.trim_start();
    if spaced.len() == rest.len() {
        return None;
    }
    let inner = spaced.strip_prefix('[')?;
    let close = inner.find(']')?;
    let (marker, after) = (&inner[..close], &inner[close + 1..]);
    let text = after.trim_start();
    if text.len() == after.len() {
        return None;
    }
    Some((marker, dot_run(text)))
}

/// `^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z)\s+(.*)`
fn split_iso_prefix(text: &str) -> Option<(&str, &str)> {
    const SHAPE: &[u8] = b"dddd-dd-ddTdd:dd:dd";
    let b = text.as_bytes();
    if b.len() < SHAPE.len()
        || !SHAPE.iter().zip(b).all(|(s, c)| match s {
            b'd' => c.is_ascii_digit(),
            other => other == c,
        })
    {
        return None;
    }
    let mut end = SHAPE.len();
    if b.get(end) == Some(&b'.') {
        let digits = b[end + 1..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits == 0 {
            return None;
        }
        end += 1 + digits;
    }
    if b.get(end) != Some(&b'Z') {
        return None;
    }
    let (stamp, rest) = text.split_at(end + 1);
    let body = rest.trim_start();
    (body.len() < rest.len()).then(|| (stamp, dot_run(body)))
}

/// `^\s{2,}>\s`: the rest of a prompt line.
fn prompt_line(line: &str) -> Option<&str> {
    let indent = line.chars().take_while(|c| c.is_whitespace()).count();
    if indent < 2 {
        return None;
    }
    let rest = line.trim_start().strip_prefix('>')?;
    let mut chars = rest.chars();
    chars.next().filter(|c| c.is_whitespace())?;
    Some(chars.as_str())
}

fn is_legacy_header(line: &str) -> bool {
    line.strip_prefix('#')
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

fn is_todo_id(s: &str) -> bool {
    s.len() == 8
        && s.bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
}

pub fn parse_todos(md: &str) -> TodoData {
    if md.is_empty() {
        return TodoData::default();
    }
    let Frontmatter {
        milestones,
        color,
        remaining,
    } = parse_frontmatter(md);
    let lines: Vec<&str> = remaining
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let is_legacy_format = lines.iter().any(|l| is_legacy_header(l));

    let mut items: Vec<TodoItem> = Vec::new();
    let mut legacy_group = String::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.is_empty() {
            i += 1;
            continue;
        }
        if is_legacy_format && is_legacy_header(line) {
            legacy_group = js_trim(line[1..].trim_start())
                .to_lowercase()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join("-");
            i += 1;
            continue;
        }
        let Some((marker, text)) = split_todo_line(line) else {
            i += 1;
            continue;
        };
        let status = TodoStatus::from_marker(marker);
        let mut raw_text = js_trim(text).to_string();

        // Legacy ISO timestamp prefix.
        let mut created_at: Option<String> = None;
        if let Some((stamp, rest)) = split_iso_prefix(&raw_text) {
            let (stamp, rest) = (stamp.to_string(), js_trim(rest).to_string());
            created_at = Some(stamp);
            raw_text = rest;
        }

        let (without_tags, mut tags) = take_tokens(&raw_text, '#');
        if is_legacy_format && !legacy_group.is_empty() && !tags.contains(&legacy_group) {
            tags.push(legacy_group.clone());
        }
        let (without_milestone, milestones_found) = take_tokens(js_trim(&without_tags), '!');
        let milestone_id = milestones_found.last().cloned();
        let (without_priority, priority) = take_priority(js_trim(&without_milestone));
        let raw_text = js_trim(&without_priority).to_string();

        let mut updated_at = None;
        let mut due = None;
        let mut repeat = None;
        let mut done_log = None;
        let mut todo_id = None;
        let meta = js_trim(lines.get(i + 1).copied().unwrap_or(""));
        if ["updated", "created", "due", "repeat", "done", "id"]
            .iter()
            .any(|name| meta.starts_with(&format!("::{name}::")))
        {
            due = parse_due(meta_field(meta, "due"));
            repeat = parse_repeat(meta_field(meta, "repeat"));
            let log: Vec<String> = meta_field(meta, "done")
                .split(',')
                .filter(|d| parse_due(js_trim(d)).is_some() && !d.contains('T'))
                .map(|d| js_trim(d).to_string())
                .collect();
            if !log.is_empty() {
                done_log = Some(log);
            }
            let raw_id = meta_field(meta, "id");
            if is_todo_id(raw_id) {
                todo_id = Some(raw_id.to_string());
            }
            updated_at = meta_capture(meta, "updated", true).and_then(|n| n.parse().ok());
            if created_at.is_none() {
                created_at = meta_capture(meta, "created", false).map(str::to_string);
            }
            i += 1;
        }

        let mut prompt_lines = Vec::new();
        let mut ref_file = None;
        while let Some(rest) = lines.get(i + 1).and_then(|l| prompt_line(l)) {
            i += 1;
            let content = js_trim(rest);
            match content.strip_prefix("ref:") {
                Some(path) => ref_file = Some(js_trim(path).to_string()),
                None => prompt_lines.push(content.to_string()),
            }
        }
        let has_ref = ref_file.as_deref().is_some_and(|r| !r.is_empty());
        let prompt = (!prompt_lines.is_empty() || has_ref).then_some(TodoPrompt {
            lines: prompt_lines,
            ref_file,
        });

        items.push(TodoItem {
            id: format!("item-{}", items.len()),
            text: raw_text,
            status,
            tags,
            milestone_id,
            priority,
            prompt,
            created_at,
            updated_at,
            due_date: due.as_ref().map(|d| d.date.clone()),
            due_time: due.and_then(|d| d.time),
            repeat,
            done_log,
            todo_id,
        });
        i += 1;
    }

    TodoData {
        milestones,
        items,
        is_legacy_format,
        color,
    }
}

// ─── Serialize ───────────────────────────────────────────────────────────────

pub fn serialize_todos(data: &TodoData) -> String {
    let mut out = serialize_frontmatter(&data.milestones, data.color.as_deref());
    for item in &data.items {
        let tags = item
            .tags
            .iter()
            .map(|t| format!("#{t}"))
            .collect::<Vec<_>>()
            .join(" ");
        let milestone = item
            .milestone_id
            .as_deref()
            .filter(|m| !m.is_empty())
            .map(|m| format!("!{m}"))
            .unwrap_or_default();
        let priority = item
            .priority
            .map(|p| format!("^{}", p.as_str()))
            .unwrap_or_default();
        let suffix = [tags, milestone, priority]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        out.push_str(&format!("- {} {}", item.status.marker(), item.text));
        if !suffix.is_empty() {
            out.push(' ');
            out.push_str(&suffix);
        }
        out.push('\n');

        let due = format_due(item.due_date.as_deref(), item.due_time.as_deref());
        let done_log = item
            .done_log
            .as_ref()
            .filter(|l| !l.is_empty())
            .map(|l| l.join(","));
        let updated = item.updated_at.filter(|u| *u != 0);
        let created = item.created_at.as_deref().filter(|c| !c.is_empty());
        let todo_id = item.todo_id.as_deref().filter(|i| !i.is_empty());
        let mut meta: Vec<String> = Vec::new();
        if let Some(u) = updated {
            meta.push(format!("::updated:: {u}"));
        }
        if let Some(c) = created {
            meta.push(format!("::created:: {c}"));
        }
        if let Some(d) = &due {
            meta.push(format!("::due:: {d}"));
        }
        if let Some(r) = &item.repeat {
            meta.push(format!("::repeat:: {}", format_repeat(r)));
        }
        if let Some(l) = &done_log {
            meta.push(format!("::done:: {l}"));
        }
        if let Some(id) = todo_id {
            meta.push(format!("::id:: {id}"));
        }
        if !meta.is_empty() {
            out.push_str(&meta.join(" "));
            out.push('\n');
        }

        if let Some(prompt) = &item.prompt {
            for line in &prompt.lines {
                out.push_str(&format!("  > {line}\n"));
            }
            if let Some(r) = prompt.ref_file.as_deref().filter(|r| !r.is_empty()) {
                out.push_str(&format!("  > ref:{r}\n"));
            }
        }
    }
    out
}

// ─── Mutations ───────────────────────────────────────────────────────────────

/// Random 8-char `[0-9a-z]` id; uniqueness across a repo is the caller's concern.
pub fn new_todo_id() -> String {
    const ID_CHARS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        let nanos = Timestamp::now().as_nanosecond();
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (nanos >> (i * 8)) as u8;
        }
    }
    bytes
        .iter()
        .map(|b| char::from(ID_CHARS[usize::from(*b) % 36]))
        .collect()
}

/// `2026-09-24T07:05:03.000Z`, as `Date.prototype.toISOString`.
pub(super) fn iso_string(ms: i64) -> String {
    let ts = Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH);
    let z = ts.to_zoned(TimeZone::UTC);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        z.year(),
        z.month(),
        z.day(),
        z.hour(),
        z.minute(),
        z.second(),
        z.millisecond()
    )
}

/// A backlog todo at the end, with a fresh `::id::`, created at `now_ms`.
pub fn add_todo(
    data: &TodoData,
    text: &str,
    tags: Vec<String>,
    milestone_id: Option<&str>,
    prompt: Option<TodoPrompt>,
    now_ms: i64,
) -> TodoData {
    let mut next = data.clone();
    next.items.push(TodoItem {
        id: format!("item-{}", data.items.len()),
        text: text.to_string(),
        status: TodoStatus::Backlog,
        tags,
        milestone_id: milestone_id.map(str::to_string),
        priority: None,
        prompt,
        created_at: Some(iso_string(now_ms)),
        updated_at: Some(now_ms.max(0).unsigned_abs()),
        due_date: None,
        due_time: None,
        repeat: None,
        done_log: None,
        todo_id: Some(new_todo_id()),
    });
    next
}

/// Move the item at `from` to index `to`; out-of-range indexes leave the data unchanged.
pub fn move_todo(data: &TodoData, from: usize, to: usize) -> TodoData {
    let n = data.items.len();
    if from == to || from >= n || to >= n {
        return data.clone();
    }
    let mut next = data.clone();
    let item = next.items.remove(from);
    next.items.insert(to, item);
    next
}

/// Set or clear (`None`) an item's due date; an unknown id or an invalid value changes nothing.
pub fn set_todo_due(data: &TodoData, id: &str, due: Option<&TodoDue>, now_ms: i64) -> TodoData {
    let Some(index) = data.items.iter().position(|item| item.id == id) else {
        return data.clone();
    };
    let valid = match due {
        None => None,
        Some(due) => {
            let text = match &due.time {
                Some(time) => format!("{}T{time}", due.date),
                None => due.date.clone(),
            };
            match parse_due(&text) {
                Some(valid) => Some(valid),
                None => return data.clone(),
            }
        }
    };
    let mut next = data.clone();
    let item = &mut next.items[index];
    item.due_date = valid.as_ref().map(|d| d.date.clone());
    item.due_time = valid.and_then(|d| d.time);
    item.updated_at = Some(now_ms.max(0).unsigned_abs());
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(data: &TodoData) -> Vec<&str> {
        data.items.iter().map(|i| i.text.as_str()).collect()
    }

    #[test]
    fn reads_milestones_and_todos_the_way_the_console_writes_them() {
        let md = [
            "---",
            "milestones:",
            "  - id: v1",
            "    name: Launch",
            "    dueDate: 2026-09-30",
            "---",
            "",
            "- [>] Implement demo mode #dev !v1",
            "::created:: 2026-09-01T00:00:00.000Z",
            "- [x] Done thing",
        ]
        .join("\n");
        let data = parse_todos(&md);
        assert_eq!(
            data.milestones,
            vec![Milestone {
                id: "v1".into(),
                name: "Launch".into(),
                due_date: Some("2026-09-30".into())
            }]
        );
        let (a, b) = (&data.items[0], &data.items[1]);
        assert_eq!(a.text, "Implement demo mode");
        assert_eq!(a.status, TodoStatus::InProgress);
        assert_eq!(a.tags, vec!["dev"]);
        assert_eq!(a.milestone_id.as_deref(), Some("v1"));
        assert_eq!(a.created_at.as_deref(), Some("2026-09-01T00:00:00.000Z"));
        assert_eq!(
            (b.text.as_str(), b.status),
            ("Done thing", TodoStatus::Done)
        );
    }

    #[test]
    fn moves_an_item_down_and_up_and_ignores_out_of_range() {
        let data = parse_todos("- [ ] a\n- [ ] b\n- [ ] c\n");
        assert_eq!(texts(&move_todo(&data, 0, 2)), ["b", "c", "a"]);
        assert_eq!(texts(&move_todo(&data, 2, 0)), ["c", "a", "b"]);
        assert_eq!(move_todo(&data, 0, 5), data);
        assert_eq!(move_todo(&data, 7, 1), data);
    }

    #[test]
    fn round_trips_the_file_color() {
        let both = "---\ncolor: sky\nmilestones:\n  - id: v1\n    name: L\n---\n\n- [ ] a\n";
        let d = parse_todos(both);
        assert_eq!(d.color.as_deref(), Some("sky"));
        assert_eq!(d.milestones.len(), 1);
        assert_eq!(parse_todos(&serialize_todos(&d)), d);
        let only = serialize_todos(&TodoData {
            color: Some("pink".into()),
            ..parse_todos("- [ ] a\n")
        });
        assert_eq!(only, "---\ncolor: pink\n---\n\n- [ ] a\n");
        assert_eq!(parse_todos(&only).color.as_deref(), Some("pink"));
    }

    #[test]
    fn ignores_unknown_colors_and_omits_empty_frontmatter() {
        assert_eq!(
            parse_todos("---\ncolor: mauve\n---\n\n- [ ] a\n").color,
            None
        );
        assert_eq!(serialize_todos(&parse_todos("- [ ] a\n")), "- [ ] a\n");
    }

    #[test]
    fn round_trips_the_priority_token_after_tags_and_milestone() {
        let md = "- [ ] fix it #dev !v1 ^super-high\n- [>] other ^high\n- [ ] x ^ultra-high\n";
        let d = parse_todos(md);
        let got: Vec<_> = d.items.iter().map(|i| i.priority).collect();
        assert_eq!(
            got,
            [
                Some(TodoPriority::SuperHigh),
                Some(TodoPriority::High),
                Some(TodoPriority::UltraHigh)
            ]
        );
        assert_eq!(d.items[0].text, "fix it");
        assert_eq!(d.items[0].tags, vec!["dev"]);
        assert_eq!(d.items[0].milestone_id.as_deref(), Some("v1"));
        assert_eq!(serialize_todos(&d), md);
    }

    #[test]
    fn keeps_unknown_caret_tokens_in_the_text() {
        let d = parse_todos("- [ ] a ^foo b\n");
        assert_eq!(d.items[0].text, "a ^foo b");
        assert_eq!(d.items[0].priority, None);
    }

    #[test]
    fn parses_a_date_only_and_a_timed_due_on_the_metadata_line() {
        let md = "- [ ] a\n::updated:: 1 ::created:: 2026-01-01T00:00:00.000Z ::due:: 2026-11-10\n- [ ] b\n::due:: 2026-11-10T14:00\n";
        let d = parse_todos(md);
        let (a, b) = (&d.items[0], &d.items[1]);
        assert_eq!(a.due_date.as_deref(), Some("2026-11-10"));
        assert_eq!(a.updated_at, Some(1));
        assert_eq!(a.due_time, None);
        assert_eq!(b.due_date.as_deref(), Some("2026-11-10"));
        assert_eq!(b.due_time.as_deref(), Some("14:00"));
    }

    #[test]
    fn round_trips_due_dates_and_keeps_prompts_after_the_metadata_line() {
        let md = "- [ ] a #x\n::updated:: 5 ::due:: 2026-11-10T09:30\n  > prompt\n- [ ] b\n::due:: 2026-12-01\n";
        let d = parse_todos(md);
        assert_eq!(d.items[0].prompt.as_ref().unwrap().lines, vec!["prompt"]);
        assert_eq!(serialize_todos(&d), md);
    }

    #[test]
    fn leaves_files_without_due_dates_unchanged_byte_for_byte() {
        let md = "---\nmilestones:\n  - id: v1\n    name: V1\n    dueDate: 2026-09-30\n---\n\n- [>] a #t !v1\n::updated:: 9 ::created:: 2026-01-01T00:00:00.000Z\n- [ ] b\n";
        let d = parse_todos(md);
        assert!(
            d.items
                .iter()
                .all(|i| i.due_date.is_none() && i.due_time.is_none())
        );
        assert_eq!(serialize_todos(&d), md);
    }

    #[test]
    fn ignores_malformed_due_values() {
        for bad in [
            "tomorrow",
            "2026-13-01",
            "2026-02-30",
            "2026-11-10T25:00",
            "2026-11-10T9:00",
            "2026-11-10 14:00",
        ] {
            let d = parse_todos(&format!("- [ ] a\n::updated:: 1 ::due:: {bad}\n"));
            assert_eq!(d.items[0].due_date, None, "{bad}");
            assert_eq!(d.items[0].updated_at, Some(1));
        }
    }

    #[test]
    fn set_todo_due_sets_clears_and_bumps_updated_at() {
        let d = parse_todos("- [ ] a\n");
        let due = TodoDue {
            date: "2026-11-10".into(),
            time: Some("08:00".into()),
        };
        let s = set_todo_due(&d, "item-0", Some(&due), 7);
        assert_eq!(s.items[0].due_date.as_deref(), Some("2026-11-10"));
        assert_eq!(s.items[0].due_time.as_deref(), Some("08:00"));
        assert_eq!(s.items[0].updated_at, Some(7));
        assert!(serialize_todos(&s).ends_with("::due:: 2026-11-10T08:00\n"));
        let c = set_todo_due(&s, "item-0", None, 8);
        assert_eq!((&c.items[0].due_date, &c.items[0].due_time), (&None, &None));
        assert!(!serialize_todos(&c).contains("::due::"));
        let date_only = TodoDue {
            date: "2026-11-10".into(),
            time: None,
        };
        assert_eq!(set_todo_due(&d, "nope", Some(&date_only), 1), d);
        let bad = TodoDue {
            date: "bad".into(),
            time: None,
        };
        assert_eq!(set_todo_due(&d, "item-0", Some(&bad), 1), d);
    }

    #[test]
    fn format_due_renders_the_stored_value() {
        assert_eq!(
            format_due(Some("2026-11-10"), None).as_deref(),
            Some("2026-11-10")
        );
        assert_eq!(
            format_due(Some("2026-11-10"), Some("14:00")).as_deref(),
            Some("2026-11-10T14:00")
        );
        assert_eq!(format_due(None, None), None);
    }

    const LINE: &str = "- [ ] a\n::updated:: 5 ::created:: 2026-01-01T00:00:00.000Z ::due:: 2026-02-01 ::id:: abc123xz\n";

    #[test]
    fn parses_and_round_trips_the_id_last_on_the_metadata_line() {
        let data = parse_todos(LINE);
        assert_eq!(data.items[0].todo_id.as_deref(), Some("abc123xz"));
        assert_eq!(data.items[0].due_date.as_deref(), Some("2026-02-01"));
        assert_eq!(serialize_todos(&data), LINE);
    }

    #[test]
    fn keeps_id_less_todos_id_less_and_ignores_malformed_ids() {
        let md = "- [ ] a\n::updated:: 5\n";
        assert_eq!(parse_todos(md).items[0].todo_id, None);
        assert_eq!(serialize_todos(&parse_todos(md)), md);
        assert_eq!(parse_todos("- [ ] a\n::id:: BAD\n").items[0].todo_id, None);
    }

    #[test]
    fn preserves_the_id_through_set_todo_due() {
        let d = parse_todos(LINE);
        let due = TodoDue {
            date: "2026-03-01".into(),
            time: None,
        };
        let e = set_todo_due(&d, "item-0", Some(&due), 9);
        assert_eq!(e.items[0].todo_id.as_deref(), Some("abc123xz"));
    }

    #[test]
    fn gives_new_todos_a_random_id() {
        let a = add_todo(&parse_todos(""), "x", vec![], None, None, 1);
        let id = a.items[0].todo_id.clone().unwrap();
        assert!(is_todo_id(&id), "{id}");
        assert_eq!(parse_todos(&serialize_todos(&a)).items[0].todo_id, Some(id));
        assert_ne!(new_todo_id(), new_todo_id());
    }

    #[test]
    fn add_todo_writes_the_iso_created_stamp() {
        let a = add_todo(
            &TodoData::default(),
            "x",
            vec![],
            None,
            None,
            1_790_233_503_000,
        );
        assert_eq!(
            a.items[0].created_at.as_deref(),
            Some("2026-09-24T07:05:03.000Z")
        );
        assert_eq!(a.items[0].updated_at, Some(1_790_233_503_000));
    }

    #[test]
    fn reads_repeat_done_log_prompt_and_legacy_groups() {
        let md = "- [ ] a\n::due:: 2026-01-01 ::repeat:: weekly:mon,thu ::done:: 2025-12-29,bad,2026-01-01T09:00\n  > l1\n  > ref:p.md\n";
        let d = parse_todos(md);
        let item = &d.items[0];
        assert_eq!(item.done_log, Some(vec!["2025-12-29".to_string()]));
        assert_eq!(
            item.prompt,
            Some(TodoPrompt {
                lines: vec!["l1".into()],
                ref_file: Some("p.md".into())
            })
        );
        assert_eq!(
            serialize_todos(&d),
            "- [ ] a\n::due:: 2026-01-01 ::repeat:: weekly:mon,thu ::done:: 2025-12-29\n  > l1\n  > ref:p.md\n"
        );
        let legacy = parse_todos("# Home Stuff\n- [ ] 2026-01-02T03:04:05Z Fix #x\n");
        assert!(legacy.is_legacy_format);
        assert_eq!(legacy.items[0].tags, vec!["x", "home-stuff"]);
        assert_eq!(
            legacy.items[0].created_at.as_deref(),
            Some("2026-01-02T03:04:05Z")
        );
        assert_eq!(legacy.items[0].text, "Fix");
    }
}
