//! Adding one entry to a widget's file: each function takes the file's text and returns it with
//! the entry added, parsed and written back the way the widget itself does.
//!
//! Port of REF `formats/entries.ts` (`addTodoEntry`, `addActionLogEntry`, `addEventEntry`,
//! `addPromptEntry`, `addCommandEntry`, `splitInlineTags`). Every function fails with a message
//! to show when the entry cannot be written. `now_ms` is Unix ms (REF `now = new Date()`).

use anyhow::{Result, bail};

use super::action_log::{append_action, parse_action_log, serialize_action_log};
use super::commands::add_command;
use super::events::{EventEntry, parse_events, serialize_events};
use super::prompts::{add_prompt, parse_prompts, serialize_prompts};
use super::todos::{
    TodoDue, TodoPrompt, add_todo, move_todo, parse_todos, serialize_todos, set_todo_due,
    take_tokens,
};

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// `Call #admin the bank` -> `Call the bank` and `["admin"]`: tags typed into the text itself.
pub fn split_inline_tags(input: &str) -> (String, Vec<String>) {
    let (without, tags) = take_tokens(input, '#');
    let text = without.split_whitespace().collect::<Vec<_>>().join(" ");
    (text, tags)
}

fn unique(tags: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        if !tag.is_empty() && !out.contains(&tag) {
            out.push(tag);
        }
    }
    out
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Position {
    Top,
    /// The default; streams add new items on top.
    #[default]
    End,
}

#[derive(Debug, Clone, Default)]
pub struct TodoEntry {
    /// `#tags` typed into the text join `tags`.
    pub text: String,
    pub tags: Vec<String>,
    pub milestone_id: Option<String>,
    pub prompt: Option<TodoPrompt>,
    pub due: Option<TodoDue>,
    pub position: Position,
}

/// A backlog todo at the end (or top) of a `.todos.md`.
pub fn add_todo_entry(content: &str, entry: &TodoEntry, now_ms: i64) -> Result<String> {
    let (text, inline) = split_inline_tags(&entry.text);
    if text.is_empty() {
        bail!("Nothing to add");
    }
    let tags = unique(entry.tags.iter().cloned().chain(inline));
    let added = add_todo(
        &parse_todos(content),
        &text,
        tags,
        entry.milestone_id.as_deref(),
        entry.prompt.clone(),
        now_ms,
    );
    let last_id = added.items.last().map(|item| item.id.clone());
    let data = match (&entry.due, last_id) {
        (Some(due), Some(id)) => set_todo_due(&added, &id, Some(due), now_ms),
        _ => added,
    };
    let data = if entry.position == Position::Top {
        move_todo(&data, data.items.len() - 1, 0)
    } else {
        data
    };
    Ok(serialize_todos(&data))
}

#[derive(Debug, Clone, Default)]
pub struct ActionLogEntryInput {
    /// Kept as typed, `#tags` and all.
    pub description: String,
    /// Appended to the description as `#tag` unless it already has them.
    pub tags: Vec<String>,
}

/// `- YYYY-MM-DD HH:mm:ss description #tags` (local time) at the end of an `.actionlog.md`.
pub fn add_action_log_entry(
    content: &str,
    entry: &ActionLogEntryInput,
    now_ms: i64,
) -> Result<String> {
    let description = js_trim(&entry.description);
    if description.is_empty() {
        bail!("Nothing to add");
    }
    Ok(serialize_action_log(&append_action(
        &parse_action_log(content),
        description,
        &entry.tags,
        now_ms,
    )))
}

#[derive(Debug, Clone, Default)]
pub struct EventInput {
    pub name: String,
    pub r#type: String,
    pub start_date: String,
    /// Empty or absent: the event ends the day it starts.
    pub end_date: Option<String>,
}

fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        })
}

/// A `name;type;start;end` row in an `.events.csv`. A birthday is one day, and a missing end
/// date means the event ends the day it starts.
pub fn add_event_entry(content: &str, entry: &EventInput) -> Result<String> {
    let name = js_trim(&entry.name);
    if name.is_empty() {
        bail!("An event needs a name");
    }
    // The file is `;`-separated with no quoting, so a `;` would split the name into columns.
    if name.contains(';') {
        bail!("An event name cannot contain \u{201c};\u{201d}");
    }
    let mut kind = js_trim(&entry.r#type).to_lowercase();
    if kind.is_empty() {
        kind = "general".to_string();
    }
    if !kind
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        bail!("The type is one word, like general or birthday");
    }
    let start = js_trim(&entry.start_date);
    if !is_iso_date(start) {
        bail!("The start date is YYYY-MM-DD");
    }
    let end = if kind == "birthday" {
        start
    } else {
        entry
            .end_date
            .as_deref()
            .map(js_trim)
            .filter(|e| !e.is_empty())
            .unwrap_or(start)
    };
    if !is_iso_date(end) {
        bail!("The end date is YYYY-MM-DD");
    }
    if end < start {
        bail!("The event ends before it starts");
    }
    let mut data = parse_events(content);
    data.entries.push(EventEntry {
        name: name.to_string(),
        r#type: kind,
        start_date: start.to_string(),
        end_date: end.to_string(),
    });
    Ok(serialize_events(&data))
}

/// A `## Title #tags` section at the end of a `.prompts.md`.
pub fn add_prompt_entry(content: &str, title: &str, tags: &[String], body: &str) -> Result<String> {
    if split_inline_tags(title).0.is_empty() {
        bail!("A prompt needs a title");
    }
    if js_trim(body).is_empty() {
        bail!("Nothing to add");
    }
    Ok(serialize_prompts(&add_prompt(
        &parse_prompts(content),
        title,
        tags,
        body,
    )))
}

/// A `## Title #tags` section with the command in a `sh` block, at the end of a `.commands.md`.
pub fn add_command_entry(
    content: &str,
    title: &str,
    tags: &[String],
    command: &str,
    note: Option<&str>,
) -> Result<String> {
    if split_inline_tags(title).0.is_empty() {
        bail!("A command needs a title");
    }
    if js_trim(command).is_empty() {
        bail!("Nothing to add");
    }
    Ok(add_command(
        content,
        title,
        tags,
        command,
        note.unwrap_or(""),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::action_log::parse_action_log;
    use crate::formats::commands::{CommandEntry, parse_commands};
    use crate::formats::events::parse_events;
    use crate::formats::prompts::{Prompt, parse_prompts};
    use crate::formats::todos::{TodoPriority, TodoStatus, iso_string, parse_todos};
    use jiff::tz::TimeZone;

    /// Unix ms of 2026-09-24 07:05:03 local, like `new Date(2026, 8, 24, 7, 5, 3)`.
    fn now() -> i64 {
        jiff::civil::date(2026, 9, 24)
            .at(7, 5, 3, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    fn err(r: Result<String>) -> String {
        r.unwrap_err().to_string()
    }

    #[test]
    fn split_inline_tags_takes_tags_out_of_the_text() {
        assert_eq!(
            split_inline_tags("Call #admin the  bank #urgent"),
            (
                "Call the bank".to_string(),
                vec!["admin".into(), "urgent".into()]
            )
        );
    }

    #[test]
    fn add_todo_entry_merges_tags_and_writes_as_the_widget_does() {
        let entry = TodoEntry {
            text: "Call #admin the bank".into(),
            tags: vec!["home".into()],
            ..TodoEntry::default()
        };
        let next = add_todo_entry("- [x] Done\n", &entry, now()).unwrap();
        let (head, id_line) = next.split_at(next.len() - 9);
        assert_eq!(
            head,
            format!(
                "- [x] Done\n- [ ] Call the bank #home #admin\n::updated:: {} ::created:: {} ::id:: ",
                now(),
                iso_string(now())
            )
        );
        let id = &id_line[..8];
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
        );
        assert!(id_line.ends_with('\n'));
        let item = &parse_todos(&next).items[1];
        assert_eq!(item.text, "Call the bank");
        assert_eq!(item.status, TodoStatus::Backlog);
        assert_eq!(item.tags, vec!["home", "admin"]);
    }

    #[test]
    fn add_todo_entry_puts_the_todo_first_when_position_is_top() {
        let entry = TodoEntry {
            text: "New".into(),
            position: Position::Top,
            ..TodoEntry::default()
        };
        let next = add_todo_entry("- [x] Done\n", &entry, now()).unwrap();
        let texts: Vec<_> = parse_todos(&next)
            .items
            .into_iter()
            .map(|i| i.text)
            .collect();
        assert_eq!(texts, ["New", "Done"]);
    }

    #[test]
    fn add_todo_entry_keeps_milestones_and_takes_a_milestone_and_a_prompt() {
        let md = "---\nmilestones:\n  - id: v1\n    name: One\n---\n\n- [ ] Old\n";
        let entry = TodoEntry {
            text: "Ship".into(),
            milestone_id: Some("v1".into()),
            prompt: Some(TodoPrompt {
                lines: vec![],
                ref_file: Some("a.md".into()),
            }),
            ..TodoEntry::default()
        };
        let data = parse_todos(&add_todo_entry(md, &entry, now()).unwrap());
        assert_eq!(data.milestones.len(), 1);
        assert_eq!(data.milestones[0].id, "v1");
        assert_eq!(data.milestones[0].name, "One");
        assert_eq!(data.items[1].milestone_id.as_deref(), Some("v1"));
        assert_eq!(
            data.items[1].prompt.as_ref().unwrap().ref_file.as_deref(),
            Some("a.md")
        );
        assert_eq!(data.items[1].priority, None::<TodoPriority>);
    }

    #[test]
    fn add_todo_entry_takes_a_due_date() {
        let entry = TodoEntry {
            text: "Pay".into(),
            due: Some(TodoDue {
                date: "2026-10-01".into(),
                time: Some("09:00".into()),
            }),
            ..TodoEntry::default()
        };
        let next = add_todo_entry("", &entry, now()).unwrap();
        assert!(next.contains(" ::due:: 2026-10-01T09:00 ::id:: "), "{next}");
    }

    #[test]
    fn add_todo_entry_refuses_a_todo_with_no_text() {
        let entry = TodoEntry {
            text: " #only-a-tag ".into(),
            ..TodoEntry::default()
        };
        assert!(err(add_todo_entry("", &entry, now())).contains("Nothing to add"));
    }

    #[test]
    fn add_action_log_entry_stamps_local_time_keeping_the_text_as_typed() {
        let entry = ActionLogEntryInput {
            description: "Shipped #work it".into(),
            tags: vec!["release".into()],
        };
        let next = add_action_log_entry(
            "---\n---\n\n# Action Log\n\n- 2026-09-23 10:00:00 Old",
            &entry,
            now(),
        )
        .unwrap();
        assert_eq!(
            next.rsplit('\n').next().unwrap(),
            "- 2026-09-24 07:05:03 Shipped #work it #release"
        );
        assert_eq!(parse_action_log(&next).entries.len(), 2);
        let blank = ActionLogEntryInput {
            description: " ".into(),
            tags: vec![],
        };
        assert!(err(add_action_log_entry("", &blank, now())).contains("Nothing to add"));
    }

    fn event(name: &str, kind: &str, start: &str, end: Option<&str>) -> EventInput {
        EventInput {
            name: name.into(),
            r#type: kind.into(),
            start_date: start.into(),
            end_date: end.map(str::to_string),
        }
    }

    #[test]
    fn add_event_entry_adds_a_row_with_the_header_for_a_new_file() {
        assert_eq!(
            add_event_entry("", &event("Trip", "general", "2026-10-01", None)).unwrap(),
            "name;type;start iso date;end iso date\nTrip;general;2026-10-01;2026-10-01\n"
        );
        let next = add_event_entry(
            "name;type;start iso date;end iso date\nA;general;2026-01-01;2026-01-02\n",
            &event("Anna", "Birthday", "1990-05-04", Some("1990-06-01")),
        )
        .unwrap();
        assert_eq!(
            parse_events(&next).entries.last().unwrap(),
            &EventEntry {
                name: "Anna".into(),
                r#type: "birthday".into(),
                start_date: "1990-05-04".into(),
                end_date: "1990-05-04".into(),
            }
        );
    }

    #[test]
    fn add_event_entry_refuses_what_the_file_cannot_hold() {
        let base = event("A", "general", "2026-10-01", None);
        let with = |f: fn(&mut EventInput)| {
            let mut e = base.clone();
            f(&mut e);
            err(add_event_entry("", &e))
        };
        assert!(with(|e| e.name = String::new()).contains("needs a name"));
        assert!(with(|e| e.name = "a;b".into()).contains("\u{201c};\u{201d}"));
        assert!(with(|e| e.start_date = "1.10.2026".into()).contains("YYYY-MM-DD"));
        assert!(with(|e| e.end_date = Some("2026-09-30".into())).contains("ends before"));
        assert!(with(|e| e.r#type = "two words".into()).contains("one word"));
    }

    #[test]
    fn add_prompt_entry_adds_a_section_the_prompts_parser_reads_back() {
        let next = add_prompt_entry(
            "# Prompts\n\n## Old #git\n\nOld body\n",
            "Review this #code",
            &[],
            "## not a heading",
        )
        .unwrap();
        assert_eq!(
            next,
            "# Prompts\n\n## Old #git\n\nOld body\n\n## Review this #code\n\n\\## not a heading\n"
        );
        assert_eq!(
            parse_prompts(&next).last().unwrap(),
            &Prompt {
                title: "Review this".into(),
                tags: vec!["code".into()],
                body: "## not a heading".into()
            }
        );
        assert!(err(add_prompt_entry("", "#only", &[], "b")).contains("needs a title"));
        assert!(err(add_prompt_entry("", "T", &[], " ")).contains("Nothing to add"));
    }

    #[test]
    fn add_command_entry_puts_the_command_in_a_sh_block() {
        let next = add_command_entry("", "Serve #dev", &[], "npx serve -p {{port}}", None).unwrap();
        assert_eq!(
            next,
            "# Commands\n\n## Serve #dev\n\n```sh\nnpx serve -p {{port}}\n```\n"
        );
        assert_eq!(
            parse_commands(&next),
            vec![CommandEntry {
                title: "Serve".into(),
                tags: vec!["dev".into()],
                command: "npx serve -p {{port}}".into(),
                note: String::new()
            }]
        );
        assert!(err(add_command_entry("", "T", &[], "", None)).contains("Nothing to add"));
    }
}
