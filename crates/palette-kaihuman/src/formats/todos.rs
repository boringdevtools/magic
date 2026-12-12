//! `.todos.md` (Todo Widget, format v2: a flat list with inline metadata).
//!
//! Port of REF `formats/todos.ts`, only the closure the palette calls through `addTodoEntry`:
//! parse and serialize (frontmatter with `color` and milestones, `[ ] [>] [x] [-]` markers, `#tags`,
//! `!milestone`, `^priority`, the `::updated:: ::created:: ::due:: ::repeat:: ::done:: ::id::`
//! metadata line, `> prompt` lines), `addTodo`, `moveTodo`, `setTodoDue`, `newTodoId`.
//!
//! Also the mutations the kh CLI needs (complete/uncomplete, update, rm, milestones), due state and
//! recurrence arithmetic.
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

// ─── Priority, due state, local time ─────────────────────────────────────────

impl TodoPriority {
    /// 1 = high, 2 = super-high, 3 = ultra-high.
    pub fn rank(self) -> u8 {
        match self {
            Self::High => 1,
            Self::SuperHigh => 2,
            Self::UltraHigh => 3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::High => "High",
            Self::SuperHigh => "Super high",
            Self::UltraHigh => "Ultra high",
        }
    }

    /// `high`, `super-high`, `ultra-high`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "high" => Some(Self::High),
            "super-high" => Some(Self::SuperHigh),
            "ultra-high" => Some(Self::UltraHigh),
            _ => None,
        }
    }
}

/// none -> high -> super-high -> ultra-high -> none.
pub fn cycle_priority(p: Option<TodoPriority>) -> Option<TodoPriority> {
    match p {
        None => Some(TodoPriority::High),
        Some(TodoPriority::High) => Some(TodoPriority::SuperHigh),
        Some(TodoPriority::SuperHigh) => Some(TodoPriority::UltraHigh),
        Some(TodoPriority::UltraHigh) => None,
    }
}

impl TodoStatus {
    /// `backlog`, `in-progress`, `done`, `rejected`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::InProgress => "in-progress",
            Self::Done => "done",
            Self::Rejected => "rejected",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Backlog, Self::InProgress, Self::Done, Self::Rejected]
            .into_iter()
            .find(|s| s.name() == name)
    }

    /// Backlog and in-progress.
    pub fn is_open(self) -> bool {
        matches!(self, Self::Backlog | Self::InProgress)
    }
}

/// Highest priority rank among open items; 0 if none.
pub fn max_priority_rank(items: &[TodoItem]) -> u8 {
    items
        .iter()
        .filter(|i| i.status.is_open())
        .filter_map(|i| i.priority.map(TodoPriority::rank))
        .max()
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueStatus {
    Overdue,
    Today,
    Upcoming,
}

fn local_zoned(ms: i64) -> jiff::Zoned {
    Timestamp::from_millisecond(ms)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned(super::dates::zone())
}

/// Local calendar date of `ms` as `YYYY-MM-DD` (system time zone, or the one `dates::set_zone` pinned).
pub fn local_date_string(ms: i64) -> String {
    let z = local_zoned(ms);
    format!("{}-{:02}-{:02}", z.year(), z.month(), z.day())
}

/// Due state of an open item at `now_ms` (local time); done, rejected and undated items have none.
pub fn due_status(item: &TodoItem, now_ms: i64) -> Option<DueStatus> {
    let due = item.due_date.as_deref()?;
    if !item.status.is_open() {
        return None;
    }
    let today = local_date_string(now_ms);
    if due < today.as_str() {
        return Some(DueStatus::Overdue);
    }
    if due > today.as_str() {
        return Some(DueStatus::Upcoming);
    }
    if let Some(time) = item.due_time.as_deref() {
        let z = local_zoned(now_ms);
        if time <= format!("{:02}:{:02}", z.hour(), z.minute()).as_str() {
            return Some(DueStatus::Overdue);
        }
    }
    Some(DueStatus::Today)
}

/// Sort comparator: earlier due first, timed before all-day on the same date, undated last.
pub fn compare_due(
    a: (Option<&str>, Option<&str>),
    b: (Option<&str>, Option<&str>),
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a.0, b.0) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(da), Some(db)) => da
            .cmp(db)
            .then_with(|| a.1.unwrap_or("99:99").cmp(b.1.unwrap_or("99:99"))),
    }
}

/// [`compare_due`] on two items.
pub fn compare_item_due(a: &TodoItem, b: &TodoItem) -> std::cmp::Ordering {
    compare_due(
        (a.due_date.as_deref(), a.due_time.as_deref()),
        (b.due_date.as_deref(), b.due_time.as_deref()),
    )
}

// ─── Recurrence arithmetic (REF `todo-repeat.ts` nextOccurrenceDate/anchorRepeat) ──

fn civil(date: &str) -> Option<jiff::civil::Date> {
    date.parse().ok()
}

fn fmt_date(d: jiff::civil::Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}

fn plus_days(d: jiff::civil::Date, days: i64) -> jiff::civil::Date {
    d.checked_add(jiff::Span::new().days(days)).unwrap_or(d)
}

/// `year`/`month` with `day` clamped to the month's length (`None` = the last day).
fn clamped_date(year: i32, month: u32, day: Option<u32>) -> Option<jiff::civil::Date> {
    let first =
        jiff::civil::Date::new(i16::try_from(year).ok()?, i8::try_from(month).ok()?, 1).ok()?;
    let max = u32::try_from(first.days_in_month()).ok()?;
    let day = day.map_or(max, |d| d.min(max));
    jiff::civil::Date::new(first.year(), first.month(), i8::try_from(day).ok()?).ok()
}

/// The first occurrence of `repeat` strictly after both `date` and `after` (`YYYY-MM-DD`).
/// `date` is the current due date and anchors the cycle. Unparsable dates come back unchanged.
pub fn next_occurrence_date(date: &str, repeat: &TodoRepeat, after: Option<&str>) -> String {
    use super::todo_repeat::MonthDay;
    let Some(start) = civil(date) else {
        return date.to_string();
    };
    let reference = after.and_then(civil).map_or(start, |a| a.max(start));
    let n = i64::from(match repeat {
        TodoRepeat::Day { interval }
        | TodoRepeat::Week { interval, .. }
        | TodoRepeat::Month { interval, .. }
        | TodoRepeat::Year { interval, .. } => (*interval).max(1),
    });
    let plain_week = matches!(repeat, TodoRepeat::Week { weekdays, .. } if weekdays.as_ref().is_none_or(Vec::is_empty));
    if matches!(repeat, TodoRepeat::Day { .. }) || plain_week {
        let step = if matches!(repeat, TodoRepeat::Day { .. }) {
            n
        } else {
            7 * n
        };
        let diff = i64::from((reference - start).get_days());
        return fmt_date(plus_days(start, (diff.div_euclid(step) + 1) * step));
    }
    let (y, m) = (i32::from(start.year()), i64::from(start.month()));
    match repeat {
        TodoRepeat::Week { weekdays, .. } => {
            let days = weekdays.clone().unwrap_or_default();
            let monday = |d: jiff::civil::Date| i64::from(d.weekday().to_monday_zero_offset());
            let week_start = plus_days(start, -monday(start));
            for i in 1..=14 * n + 7 {
                let candidate = plus_days(reference, i);
                let week = i64::from((candidate - week_start).get_days()).div_euclid(7);
                if week % n == 0 && days.contains(&u8::try_from(monday(candidate)).unwrap_or(0)) {
                    return fmt_date(candidate);
                }
            }
            fmt_date(plus_days(reference, 1))
        }
        TodoRepeat::Month { day, .. } => {
            let want = match day {
                Some(MonthDay::Last) => None,
                Some(MonthDay::Day(d)) => Some(*d),
                None => Some(u32::try_from(start.day()).unwrap_or(1)),
            };
            let months_ahead = (i64::from(reference.year()) - i64::from(y)) * 12
                + (i64::from(reference.month()) - m);
            let mut k = months_ahead.div_euclid(n).max(0);
            loop {
                let total = m - 1 + k * n;
                let year = i64::from(y) + total.div_euclid(12);
                let month = u32::try_from(total.rem_euclid(12) + 1).unwrap_or(1);
                let Some(candidate) = i32::try_from(year)
                    .ok()
                    .and_then(|yr| clamped_date(yr, month, want))
                else {
                    return date.to_string();
                };
                if candidate > reference {
                    return fmt_date(candidate);
                }
                k += 1;
            }
        }
        TodoRepeat::Year { date: on, .. } => {
            let (mm, dd) = on
                .as_deref()
                .and_then(|s| s.split_once('-'))
                .and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?)))
                .unwrap_or((
                    u32::try_from(m).unwrap_or(1),
                    u32::try_from(start.day()).unwrap_or(1),
                ));
            let mut k = ((i64::from(reference.year()) - i64::from(y)).div_euclid(n)).max(0);
            loop {
                let Some(candidate) = i32::try_from(i64::from(y) + k * n)
                    .ok()
                    .and_then(|yr| clamped_date(yr, mm, Some(dd)))
                else {
                    return date.to_string();
                };
                if candidate > reference {
                    return fmt_date(candidate);
                }
                k += 1;
            }
        }
        TodoRepeat::Day { .. } => date.to_string(),
    }
}

/// Pins a month or year rule to the due date's day, so clamping (Jan 31 -> Feb 28) does not
/// drift later occurrences. Other rules come back unchanged.
pub fn anchor_repeat(repeat: &TodoRepeat, date: &str) -> TodoRepeat {
    use super::todo_repeat::MonthDay;
    match repeat {
        TodoRepeat::Month {
            interval,
            day: None,
        } => TodoRepeat::Month {
            interval: *interval,
            day: date
                .get(8..10)
                .and_then(|d| d.parse().ok())
                .map(MonthDay::Day),
        },
        TodoRepeat::Year {
            interval,
            date: None,
        } => TodoRepeat::Year {
            interval: *interval,
            date: date.get(5..10).map(str::to_string),
        },
        other => other.clone(),
    }
}

/// Most completions kept in `::done::`, so a daily todo's line stays short.
pub const DONE_LOG_LIMIT: usize = 30;

/// The due that follows an item's current one; `None` for a todo that does not repeat.
pub fn next_due(item: &TodoItem, now_ms: i64) -> Option<TodoDue> {
    let repeat = item.repeat.as_ref()?;
    let today = local_date_string(now_ms);
    let date = next_occurrence_date(
        item.due_date.as_deref().unwrap_or(&today),
        repeat,
        Some(&today),
    );
    Some(TodoDue {
        date,
        time: item.due_time.clone(),
    })
}

// ─── More mutations (REF `setStatus`, `completeTodo`, ...; kh CLI update/rm) ──

fn stamp(now_ms: i64) -> Option<u64> {
    Some(now_ms.max(0).unsigned_abs())
}

fn index_of(data: &TodoData, id: &str) -> Option<usize> {
    data.items.iter().position(|item| item.id == id)
}

/// Completes a todo. A recurring one is not finished: its due date moves to the first occurrence
/// after both the current due date and today, today goes into `done_log` (capped), and it returns
/// to the backlog. A plain todo is marked done. An unknown id changes nothing.
pub fn complete_todo(data: &TodoData, id: &str, now_ms: i64) -> TodoData {
    let Some(index) = index_of(data, id) else {
        return data.clone();
    };
    let mut next = data.clone();
    let item = &mut next.items[index];
    let Some(rule) = item.repeat.clone() else {
        item.status = TodoStatus::Done;
        item.updated_at = stamp(now_ms);
        return next;
    };
    let today = local_date_string(now_ms);
    let repeat = anchor_repeat(&rule, item.due_date.as_deref().unwrap_or(&today));
    item.repeat = Some(repeat);
    let due = next_due(item, now_ms);
    item.status = TodoStatus::Backlog;
    item.due_date = due.map(|d| d.date);
    let mut log = item.done_log.take().unwrap_or_default();
    log.push(today);
    let skip = log.len().saturating_sub(DONE_LOG_LIMIT);
    item.done_log = Some(log.split_off(skip));
    item.updated_at = stamp(now_ms);
    next
}

/// Back to the backlog (undo of done/rejected). A todo that is already open changes nothing.
pub fn uncomplete_todo(data: &TodoData, id: &str, now_ms: i64) -> TodoData {
    let Some(index) = index_of(data, id) else {
        return data.clone();
    };
    if data.items[index].status.is_open() {
        return data.clone();
    }
    let mut next = data.clone();
    next.items[index].status = TodoStatus::Backlog;
    next.items[index].updated_at = stamp(now_ms);
    next
}

/// Sets the status of the item at `index`; `Done` on a recurring todo completes it instead.
pub fn set_status(data: &TodoData, index: usize, status: TodoStatus, now_ms: i64) -> TodoData {
    let Some(item) = data.items.get(index) else {
        return data.clone();
    };
    if status == TodoStatus::Done && item.repeat.is_some() {
        return complete_todo(data, &item.id.clone(), now_ms);
    }
    let mut next = data.clone();
    next.items[index].status = status;
    next.items[index].updated_at = stamp(now_ms);
    next
}

fn edit_item(data: &TodoData, id: &str, now_ms: i64, edit: impl FnOnce(&mut TodoItem)) -> TodoData {
    let Some(index) = index_of(data, id) else {
        return data.clone();
    };
    let mut next = data.clone();
    edit(&mut next.items[index]);
    next.items[index].updated_at = stamp(now_ms);
    next
}

/// New text; an unknown id changes nothing.
pub fn update_todo_text(data: &TodoData, id: &str, text: &str, now_ms: i64) -> TodoData {
    edit_item(data, id, now_ms, |i| i.text = text.to_string())
}

/// Replaces the tags.
pub fn set_todo_tags(data: &TodoData, id: &str, tags: Vec<String>, now_ms: i64) -> TodoData {
    edit_item(data, id, now_ms, |i| i.tags = tags)
}

/// Sets or clears (`None`) the priority.
pub fn set_todo_priority(
    data: &TodoData,
    id: &str,
    priority: Option<TodoPriority>,
    now_ms: i64,
) -> TodoData {
    edit_item(data, id, now_ms, |i| i.priority = priority)
}

/// Sets or clears (`None`) the recurrence.
pub fn set_todo_repeat(
    data: &TodoData,
    id: &str,
    repeat: Option<TodoRepeat>,
    now_ms: i64,
) -> TodoData {
    edit_item(data, id, now_ms, |i| i.repeat = repeat)
}

/// Sets or clears (`None`) the milestone reference.
pub fn set_todo_milestone(
    data: &TodoData,
    id: &str,
    milestone_id: Option<&str>,
    now_ms: i64,
) -> TodoData {
    edit_item(data, id, now_ms, |i| {
        i.milestone_id = milestone_id.map(str::to_string);
    })
}

/// Sets or clears (`None`) the prompt; unlike the others it leaves `updated_at` alone (REF).
pub fn set_todo_prompt(data: &TodoData, id: &str, prompt: Option<TodoPrompt>) -> TodoData {
    let Some(index) = index_of(data, id) else {
        return data.clone();
    };
    let mut next = data.clone();
    next.items[index].prompt = prompt;
    next
}

/// Sets or clears (`None`) the file color.
pub fn set_todo_color(data: &TodoData, color: Option<&str>) -> TodoData {
    let mut next = data.clone();
    next.color = color.map(str::to_string);
    next
}

/// Removes the item with `id`; an unknown id changes nothing. Remaining `item-N` ids keep their
/// numbers until the file is parsed again.
pub fn remove_todo(data: &TodoData, id: &str) -> TodoData {
    let mut next = data.clone();
    next.items.retain(|item| item.id != id);
    next
}

/// Fields `update_todo` may change; `None` = leave alone, `Some(None)` = clear.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TodoPatch {
    pub text: Option<String>,
    pub tags: Option<Vec<String>>,
    pub priority: Option<Option<TodoPriority>>,
    pub milestone_id: Option<Option<String>>,
    pub repeat: Option<Option<TodoRepeat>>,
    pub due: Option<Option<TodoDue>>,
    pub status: Option<TodoStatus>,
}

/// Applies `patch` to the item with `id`. An unknown id or an invalid `due` changes nothing at
/// all. The status is applied last, so completing a recurring todo sees the new due and rule.
pub fn update_todo(data: &TodoData, id: &str, patch: &TodoPatch, now_ms: i64) -> TodoData {
    if index_of(data, id).is_none() {
        return data.clone();
    }
    let mut next = data.clone();
    if let Some(text) = &patch.text {
        next = update_todo_text(&next, id, text, now_ms);
    }
    if let Some(tags) = &patch.tags {
        next = set_todo_tags(&next, id, tags.clone(), now_ms);
    }
    if let Some(priority) = patch.priority {
        next = set_todo_priority(&next, id, priority, now_ms);
    }
    if let Some(milestone) = &patch.milestone_id {
        next = set_todo_milestone(&next, id, milestone.as_deref(), now_ms);
    }
    if let Some(repeat) = &patch.repeat {
        next = set_todo_repeat(&next, id, repeat.clone(), now_ms);
    }
    if let Some(due) = &patch.due {
        let applied = set_todo_due(&next, id, due.as_ref(), now_ms);
        let invalid = due.is_some() && applied == next;
        if invalid {
            return data.clone();
        }
        next = applied;
    }
    if let Some(status) = patch.status
        && let Some(index) = index_of(&next, id)
    {
        next = set_status(&next, index, status, now_ms);
    }
    next
}

/// Adds a milestone at the end; an existing id is replaced in place (ids are unique).
pub fn add_milestone(data: &TodoData, milestone: Milestone) -> TodoData {
    let mut next = data.clone();
    match next.milestones.iter_mut().find(|m| m.id == milestone.id) {
        Some(existing) => *existing = milestone,
        None => next.milestones.push(milestone),
    }
    next
}

/// Renames and/or re-dates a milestone; `due_date: Some(None)` clears it.
pub fn update_milestone(
    data: &TodoData,
    id: &str,
    name: Option<&str>,
    due_date: Option<Option<&str>>,
) -> TodoData {
    let mut next = data.clone();
    for m in next.milestones.iter_mut().filter(|m| m.id == id) {
        if let Some(name) = name {
            m.name = name.to_string();
        }
        if let Some(due) = due_date {
            m.due_date = due.map(str::to_string);
        }
    }
    next
}

/// Removes a milestone and clears the reference on the items that used it.
pub fn remove_milestone(data: &TodoData, id: &str) -> TodoData {
    let mut next = data.clone();
    next.milestones.retain(|m| m.id != id);
    for item in &mut next.items {
        if item.milestone_id.as_deref() == Some(id) {
            item.milestone_id = None;
        }
    }
    next
}

/// The nearest milestone due today or later (`today` = `YYYY-MM-DD`).
pub fn upcoming_milestone<'a>(milestones: &'a [Milestone], today: &str) -> Option<&'a Milestone> {
    milestones
        .iter()
        .filter(|m| m.due_date.as_deref().is_some_and(|d| d >= today))
        .min_by(|a, b| a.due_date.cmp(&b.due_date))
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

    // ─── recurrence, completion, edits (ported from todos-repeat.test.ts, todos.test.ts) ───

    fn at(date: &str) -> i64 {
        date.parse::<jiff::civil::Date>()
            .unwrap()
            .at(12, 0, 0, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    fn file(meta: &str) -> TodoData {
        parse_todos(&format!("- [>] task\n{meta}\n"))
    }

    fn rule(s: &str) -> TodoRepeat {
        parse_repeat(s).unwrap()
    }

    #[test]
    fn recurrence_files_round_trip_and_stay_byte_identical_without_it() {
        let plain = "---\nmilestones:\n  - id: v1\n    name: V1\n    dueDate: 2026-12-01\n---\n\n- [ ] a #x !v1 ^high\n::updated:: 1 ::created:: 2026-01-01T00:00:00.000Z ::due:: 2026-11-10\n  > prompt\n- [x] b\n::due:: 2026-11-10T14:00\n- [-] c\n";
        let data = parse_todos(plain);
        assert!(
            data.items
                .iter()
                .all(|i| i.repeat.is_none() && i.done_log.is_none())
        );
        assert_eq!(serialize_todos(&data), plain);
        let md = "- [ ] water plants\n::updated:: 5 ::due:: 2026-11-12T09:00 ::repeat:: every 2 weeks:mon,thu ::done:: 2026-10-29,2026-11-02\n- [ ] rent\n::repeat:: monthly:last\n";
        let data = parse_todos(md);
        assert_eq!(data.items[0].repeat, Some(rule("every 2 weeks:mon,thu")));
        assert_eq!(data.items[0].due_time.as_deref(), Some("09:00"));
        assert_eq!(serialize_todos(&data), md);
        let bad =
            parse_todos("- [ ] a\n::due:: 2026-11-10 ::repeat:: hourly ::done:: nope,2026-11-01\n");
        assert_eq!(bad.items[0].repeat, None);
        assert_eq!(bad.items[0].done_log, Some(vec!["2026-11-01".to_string()]));
    }

    #[test]
    fn complete_moves_a_recurring_todo_and_logs_the_completion() {
        let data = file("::due:: 2026-11-09T08:30 ::repeat:: daily");
        let done = complete_todo(&data, "item-0", at("2026-11-09"));
        let item = &done.items[0];
        assert_eq!(item.status, TodoStatus::Backlog);
        assert_eq!(item.due_date.as_deref(), Some("2026-11-10"));
        assert_eq!(item.due_time.as_deref(), Some("08:30"));
        assert_eq!(item.done_log, Some(vec!["2026-11-09".to_string()]));
        assert!(
            serialize_todos(&done)
                .contains("::due:: 2026-11-10T08:30 ::repeat:: daily ::done:: 2026-11-09")
        );
    }

    #[test]
    fn complete_skips_occurrences_missed_while_overdue() {
        let data = file("::due:: 2026-11-02 ::repeat:: weekly:mon");
        let done = complete_todo(&data, "item-0", at("2026-11-12"));
        assert_eq!(done.items[0].due_date.as_deref(), Some("2026-11-16"));
    }

    #[test]
    fn complete_pins_month_end_rules_on_first_completion() {
        let data = file("::due:: 2026-01-31 ::repeat:: monthly");
        let feb = complete_todo(&data, "item-0", at("2026-01-31"));
        let mar = complete_todo(&feb, "item-0", at("2026-02-28"));
        assert_eq!(feb.items[0].due_date.as_deref(), Some("2026-02-28"));
        assert_eq!(mar.items[0].due_date.as_deref(), Some("2026-03-31"));
        assert!(serialize_todos(&mar).contains("::repeat:: monthly:31"));
    }

    #[test]
    fn complete_starts_from_today_without_a_due_date() {
        let data = file("::repeat:: every 3 days");
        let done = complete_todo(&data, "item-0", at("2026-11-09"));
        assert_eq!(done.items[0].due_date.as_deref(), Some("2026-11-12"));
    }

    #[test]
    fn complete_caps_the_log() {
        let mut data = file("::due:: 2026-01-01 ::repeat:: daily");
        for day in 1..=40 {
            let date = format!("2026-02-{:02}", (day % 28) + 1);
            data = complete_todo(&data, "item-0", at(&date));
        }
        assert_eq!(data.items[0].done_log.as_ref().unwrap().len(), 30);
    }

    #[test]
    fn complete_marks_a_plain_todo_done_and_ignores_unknown_ids() {
        let data = file("::due:: 2026-11-09");
        let done = complete_todo(&data, "item-0", at("2026-11-09"));
        assert_eq!(done.items[0].status, TodoStatus::Done);
        assert_eq!(done.items[0].due_date.as_deref(), Some("2026-11-09"));
        assert_eq!(complete_todo(&data, "missing", 0), data);
    }

    #[test]
    fn set_status_done_completes_recurring_todos_instead_of_finishing_them() {
        let data = file("::due:: 2000-01-01 ::repeat:: daily");
        let item = &set_status(&data, 0, TodoStatus::Done, at("2026-11-09")).items[0];
        assert_eq!(item.status, TodoStatus::Backlog);
        assert_eq!(item.done_log.as_ref().unwrap().len(), 1);
        let plain = file("::due:: 2000-01-01");
        assert_eq!(
            set_status(&plain, 0, TodoStatus::Done, 1).items[0].status,
            TodoStatus::Done
        );
        assert_eq!(set_status(&plain, 5, TodoStatus::Done, 1), plain);
    }

    #[test]
    fn uncomplete_returns_closed_todos_to_the_backlog() {
        let data = parse_todos("- [x] a\n- [-] b\n- [>] c\n");
        let back = uncomplete_todo(&data, "item-0", 5);
        assert_eq!(back.items[0].status, TodoStatus::Backlog);
        assert_eq!(back.items[0].updated_at, Some(5));
        assert_eq!(
            uncomplete_todo(&data, "item-1", 5).items[1].status,
            TodoStatus::Backlog
        );
        assert_eq!(uncomplete_todo(&data, "item-2", 5), data);
        assert_eq!(uncomplete_todo(&data, "nope", 5), data);
    }

    #[test]
    fn next_due_keeps_the_time_and_set_repeat_sets_and_clears() {
        let mut item = parse_todos("- [ ] a\n::due:: 2026-11-09T07:00 ::repeat:: daily\n")
            .items
            .remove(0);
        assert_eq!(
            next_due(&item, at("2026-11-09")),
            Some(TodoDue {
                date: "2026-11-10".into(),
                time: Some("07:00".into())
            })
        );
        item.repeat = None;
        assert_eq!(next_due(&item, 0), None);
        let data = parse_todos("- [ ] a\n::due:: 2026-11-09\n");
        let set = set_todo_repeat(&data, "item-0", Some(rule("weekly:mon")), 1);
        assert!(serialize_todos(&set).ends_with("::due:: 2026-11-09 ::repeat:: weekly:mon\n"));
        assert!(!serialize_todos(&set_todo_repeat(&set, "item-0", None, 2)).contains("::repeat::"));
        assert_eq!(set_todo_repeat(&data, "missing", None, 2), data);
    }

    #[test]
    fn next_occurrence_covers_every_unit() {
        let n = |d: &str, r: &str, after: Option<&str>| next_occurrence_date(d, &rule(r), after);
        assert_eq!(
            n("2026-11-09", "every 2 days", Some("2026-11-12")),
            "2026-11-13"
        );
        assert_eq!(n("2026-11-09", "weekly", None), "2026-11-16");
        assert_eq!(n("2026-11-09", "weekdays", None), "2026-11-10");
        assert_eq!(n("2026-11-13", "weekdays", None), "2026-11-16");
        assert_eq!(n("2026-11-09", "every 2 weeks:mon,thu", None), "2026-11-12");
        assert_eq!(n("2026-11-12", "every 2 weeks:mon,thu", None), "2026-11-23");
        assert_eq!(n("2026-01-15", "monthly:last", None), "2026-01-31");
        assert_eq!(n("2026-01-31", "monthly:last", None), "2026-02-28");
        assert_eq!(n("2026-12-15", "monthly", None), "2027-01-15");
        assert_eq!(
            n("2026-01-31", "every 3 months:31", Some("2026-08-01")),
            "2026-10-31"
        );
        assert_eq!(n("2024-02-29", "yearly", None), "2025-02-28");
        assert_eq!(n("2026-11-09", "yearly:02-29", None), "2027-02-28");
        assert_eq!(
            n("2026-11-09", "every 2 years", Some("2031-01-01")),
            "2032-11-09"
        );
        assert_eq!(n("garbage", "daily", None), "garbage");
    }

    #[test]
    fn anchor_repeat_pins_month_and_year_rules_only() {
        assert_eq!(
            anchor_repeat(&rule("monthly"), "2026-01-31"),
            rule("monthly:31")
        );
        assert_eq!(
            anchor_repeat(&rule("yearly"), "2026-03-04"),
            rule("yearly:03-04")
        );
        assert_eq!(
            anchor_repeat(&rule("monthly:5"), "2026-01-31"),
            rule("monthly:5")
        );
        assert_eq!(anchor_repeat(&rule("daily"), "2026-01-31"), rule("daily"));
    }

    #[test]
    fn due_status_is_overdue_today_or_upcoming_in_local_time() {
        let now = jiff::civil::date(2026, 11, 10)
            .at(12, 0, 0, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond();
        let item = |date: Option<&str>, time: Option<&str>, status| {
            let mut i = parse_todos("- [ ] t\n").items.remove(0);
            i.due_date = date.map(str::to_string);
            i.due_time = time.map(str::to_string);
            i.status = status;
            i
        };
        let open = TodoStatus::Backlog;
        assert_eq!(due_status(&item(None, None, open), now), None);
        let s = |d, t| due_status(&item(Some(d), t, open), now);
        assert_eq!(s("2026-11-09", None), Some(DueStatus::Overdue));
        assert_eq!(s("2026-11-10", None), Some(DueStatus::Today));
        assert_eq!(s("2026-11-10", Some("11:00")), Some(DueStatus::Overdue));
        assert_eq!(s("2026-11-10", Some("13:00")), Some(DueStatus::Today));
        assert_eq!(s("2026-11-11", None), Some(DueStatus::Upcoming));
        assert_eq!(
            due_status(&item(Some("2026-11-09"), None, TodoStatus::Done), now),
            None
        );
    }

    #[test]
    fn compare_due_sorts_by_date_then_time_undated_last() {
        let mut v = vec![
            (None, None),
            (Some("2026-11-10"), Some("14:00")),
            (Some("2026-11-10"), None),
            (Some("2026-11-09"), None),
        ];
        v.sort_by(|a, b| compare_due(*a, *b));
        assert_eq!(
            v,
            [
                (Some("2026-11-09"), None),
                (Some("2026-11-10"), Some("14:00")),
                (Some("2026-11-10"), None),
                (None, None)
            ]
        );
    }

    #[test]
    fn priority_set_cycle_and_max_rank() {
        let d = parse_todos("- [ ] a\n");
        let s = set_todo_priority(&d, "item-0", Some(TodoPriority::High), 7);
        assert_eq!(s.items[0].priority, Some(TodoPriority::High));
        assert_eq!(s.items[0].updated_at, Some(7));
        assert_eq!(
            set_todo_priority(&s, "item-0", None, 8).items[0].priority,
            None
        );
        assert_eq!(
            set_todo_priority(&d, "nope", Some(TodoPriority::High), 7),
            d
        );
        assert_eq!(cycle_priority(None), Some(TodoPriority::High));
        assert_eq!(cycle_priority(Some(TodoPriority::UltraHigh)), None);
        let d = parse_todos(
            "- [x] a ^ultra-high\n- [ ] b ^high\n- [>] c ^super-high\n- [-] d ^ultra-high\n",
        );
        assert_eq!(max_priority_rank(&d.items), 2);
        assert_eq!(max_priority_rank(&[]), 0);
        assert_eq!(
            TodoPriority::from_name("super-high"),
            Some(TodoPriority::SuperHigh)
        );
    }

    #[test]
    fn edits_keep_the_stable_id() {
        let line = "- [ ] a\n::updated:: 5 ::created:: 2026-01-01T00:00:00.000Z ::due:: 2026-02-01 ::id:: abc123xz\n";
        let d = parse_todos(line);
        let edited = [
            set_status(&d, 0, TodoStatus::Done, 9),
            set_todo_due(
                &d,
                "item-0",
                Some(&TodoDue {
                    date: "2026-03-01".into(),
                    time: None,
                }),
                9,
            ),
            set_todo_priority(&d, "item-0", Some(TodoPriority::High), 9),
            complete_todo(&d, "item-0", 9),
            update_todo_text(&d, "item-0", "z", 9),
        ];
        for e in edited {
            assert_eq!(e.items[0].todo_id.as_deref(), Some("abc123xz"));
        }
    }

    #[test]
    fn update_todo_applies_a_patch_and_status_last() {
        let d = parse_todos("- [ ] a #x\n::due:: 2026-11-09\n- [ ] b\n");
        let patch = TodoPatch {
            text: Some("renamed".into()),
            tags: Some(vec!["y".into(), "z".into()]),
            priority: Some(Some(TodoPriority::SuperHigh)),
            milestone_id: Some(Some("v1".into())),
            repeat: Some(Some(rule("weekly:mon"))),
            due: Some(Some(TodoDue {
                date: "2026-11-10".into(),
                time: Some("08:00".into()),
            })),
            status: Some(TodoStatus::Done),
        };
        let u = update_todo(&d, "item-0", &patch, at("2026-11-10"));
        let i = &u.items[0];
        assert_eq!(i.text, "renamed");
        assert_eq!(i.tags, ["y", "z"]);
        assert_eq!(i.priority, Some(TodoPriority::SuperHigh));
        assert_eq!(i.milestone_id.as_deref(), Some("v1"));
        // Done on a recurring todo completes it: due moves to the next Monday.
        assert_eq!(i.status, TodoStatus::Backlog);
        assert_eq!(i.due_date.as_deref(), Some("2026-11-16"));
        assert_eq!(i.due_time.as_deref(), Some("08:00"));
        assert_eq!(u.items[1], d.items[1]);
        let clear = TodoPatch {
            due: Some(None),
            repeat: Some(None),
            ..TodoPatch::default()
        };
        let c = update_todo(&d, "item-0", &clear, 3);
        assert_eq!(c.items[0].due_date, None);
        let bad = TodoPatch {
            text: Some("q".into()),
            due: Some(Some(TodoDue {
                date: "bad".into(),
                time: None,
            })),
            ..TodoPatch::default()
        };
        assert_eq!(update_todo(&d, "item-0", &bad, 3), d);
        assert_eq!(update_todo(&d, "nope", &patch, 3), d);
    }

    #[test]
    fn remove_todo_and_milestone_ops() {
        let d = parse_todos("- [ ] a !v1\n- [ ] b !v2\n- [ ] c\n");
        let r = remove_todo(&d, "item-1");
        assert_eq!(texts(&r), ["a", "c"]);
        assert_eq!(remove_todo(&d, "nope"), d);

        let ms = |id: &str, name: &str, due: Option<&str>| Milestone {
            id: id.into(),
            name: name.into(),
            due_date: due.map(str::to_string),
        };
        let m = add_milestone(&d, ms("v1", "One", Some("2026-12-01")));
        let m = add_milestone(&m, ms("v2", "Two", None));
        assert_eq!(m.milestones.len(), 2);
        let m = add_milestone(&m, ms("v2", "Two!", None));
        assert_eq!(m.milestones.len(), 2);
        assert_eq!(m.milestones[1].name, "Two!");
        let u = update_milestone(&m, "v1", Some("Uno"), Some(None));
        assert_eq!(
            (
                u.milestones[0].name.as_str(),
                u.milestones[0].due_date.clone()
            ),
            ("Uno", None)
        );
        let gone = remove_milestone(&m, "v1");
        assert_eq!(gone.milestones.len(), 1);
        assert_eq!(gone.items[0].milestone_id, None);
        assert_eq!(gone.items[1].milestone_id.as_deref(), Some("v2"));
        let soon = [
            ms("a", "A", Some("2026-01-01")),
            ms("b", "B", Some("2026-12-01")),
            ms("c", "C", Some("2026-11-20")),
            ms("d", "D", None),
        ];
        assert_eq!(
            upcoming_milestone(&soon, "2026-11-01").map(|m| m.id.as_str()),
            Some("c")
        );
        assert_eq!(upcoming_milestone(&soon, "2027-01-01"), None);
    }

    #[test]
    fn color_set_and_clear() {
        let d = parse_todos("- [ ] a\n");
        let c = set_todo_color(&d, Some("pink"));
        assert_eq!(serialize_todos(&c), "---\ncolor: pink\n---\n\n- [ ] a\n");
        assert_eq!(serialize_todos(&set_todo_color(&c, None)), "- [ ] a\n");
    }
}
