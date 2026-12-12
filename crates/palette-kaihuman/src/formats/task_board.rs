//! The Tasks board: one task view over every todo list, with smart lists, per-list and per-tag
//! views. Port of REF formats `task_board` (`task-board.ts`).
//! Owner: A1 (docs/plans/kh-cli-plan.md section 7).
//!
//! Time is injected (`now_ms`, Unix ms). Rows own a clone of their item and borrow their list.
//! Name and tag ordering is a case-insensitive compare, an approximation of `localeCompare`.

use std::cmp::Ordering;

use super::todo_views::{TodoView, add_days, todo_view_sections};
use super::todos::{DueStatus, TodoItem, compare_item_due, due_status, local_date_string};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskList {
    pub path: String,
    pub name: String,
    /// One of `TODO_COLORS`.
    pub color: Option<String>,
    pub items: Vec<TodoItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRow<'a> {
    pub item: TodoItem,
    pub list: &'a TaskList,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskSmartView {
    Today,
    Week,
    Inbox,
    Completed,
}

impl TaskSmartView {
    pub fn id(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Week => "week",
            Self::Inbox => "inbox",
            Self::Completed => "completed",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Week => "Next 7 Days",
            Self::Inbox => "Inbox",
            Self::Completed => "Completed",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [Self::Today, Self::Week, Self::Inbox, Self::Completed]
            .into_iter()
            .find(|v| v.id() == id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskBoardView {
    Smart(TaskSmartView),
    List(String),
    Tag(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskSort {
    Due,
    List,
}

const TODOS_SUFFIX: &str = ".todos.md";

/// `<app folder>/inbox.todos.md`.
pub fn inbox_path_for(app_folder: &str) -> String {
    format!("{app_folder}/inbox{TODOS_SUFFIX}")
}

/// Display name of a list file: its base name without `.todos.md`; the inbox is "Inbox".
pub fn task_list_name(path: &str, inbox_path: &str) -> String {
    if path == inbox_path {
        return "Inbox".to_string();
    }
    let base = path.rsplit('/').next().unwrap_or(path);
    base.strip_suffix(TODOS_SUFFIX).unwrap_or(base).to_string()
}

fn flatten(sections: Vec<super::todo_views::TodoViewSection>) -> Vec<TodoItem> {
    sections.into_iter().flat_map(|s| s.items).collect()
}

/// Today includes overdue items; Next 7 Days does too, as it is everything due by the 7th day.
fn dated_items(items: &[TodoItem], view: TodoView, now_ms: i64) -> Vec<TodoItem> {
    let today = flatten(todo_view_sections(items, TodoView::Today, now_ms));
    if view == TodoView::Today {
        return today;
    }
    let mut out: Vec<TodoItem> = today
        .into_iter()
        .filter(|i| due_status(i, now_ms) == Some(DueStatus::Overdue))
        .collect();
    for item in flatten(todo_view_sections(items, TodoView::Week, now_ms)) {
        if !out.iter().any(|o| o.id == item.id) {
            out.push(item);
        }
    }
    out
}

fn rows<'a>(list: &'a TaskList, items: Vec<TodoItem>) -> impl Iterator<Item = TaskRow<'a>> {
    items.into_iter().map(move |item| TaskRow { item, list })
}

fn open_items(list: &TaskList) -> Vec<TodoItem> {
    list.items
        .iter()
        .filter(|i| i.status.is_open())
        .cloned()
        .collect()
}

/// Unsorted rows a view shows; every view but Completed lists open items only.
pub fn task_rows<'a>(
    lists: &'a [TaskList],
    view: &TaskBoardView,
    inbox_path: &str,
    now_ms: i64,
) -> Vec<TaskRow<'a>> {
    match view {
        TaskBoardView::List(path) => lists
            .iter()
            .filter(|l| &l.path == path)
            .flat_map(|l| rows(l, open_items(l)))
            .collect(),
        TaskBoardView::Tag(tag) => lists
            .iter()
            .flat_map(|l| {
                let tagged = open_items(l)
                    .into_iter()
                    .filter(|i| i.tags.contains(tag))
                    .collect();
                rows(l, tagged)
            })
            .collect(),
        TaskBoardView::Smart(TaskSmartView::Today) => lists
            .iter()
            .flat_map(|l| rows(l, dated_items(&l.items, TodoView::Today, now_ms)))
            .collect(),
        TaskBoardView::Smart(TaskSmartView::Week) => lists
            .iter()
            .flat_map(|l| rows(l, dated_items(&l.items, TodoView::Week, now_ms)))
            .collect(),
        TaskBoardView::Smart(TaskSmartView::Inbox) => task_rows(
            lists,
            &TaskBoardView::List(inbox_path.to_string()),
            inbox_path,
            now_ms,
        ),
        TaskBoardView::Smart(TaskSmartView::Completed) => {
            let mut done: Vec<TaskRow> = lists
                .iter()
                .flat_map(|l| {
                    let done = l
                        .items
                        .iter()
                        .filter(|i| i.status == super::todos::TodoStatus::Done)
                        .cloned()
                        .collect();
                    rows(l, done)
                })
                .collect();
            done.sort_by(|a, b| {
                b.item
                    .updated_at
                    .unwrap_or(0)
                    .cmp(&a.item.updated_at.unwrap_or(0))
            });
            done
        }
    }
}

fn name_cmp(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// By due: earliest first, undated last. By list: list name, then due. Stable otherwise.
pub fn sort_task_rows<'a>(rows: &[TaskRow<'a>], sort: TaskSort) -> Vec<TaskRow<'a>> {
    let mut out = rows.to_vec();
    out.sort_by(|a, b| {
        let by_list = if sort == TaskSort::List {
            name_cmp(&a.list.name, &b.list.name)
        } else {
            Ordering::Equal
        };
        by_list.then_with(|| compare_item_due(&a.item, &b.item))
    });
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmartCounts {
    pub today: usize,
    pub week: usize,
    pub inbox: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskBoardCounts {
    pub smart: SmartCounts,
    /// Open items per list path, in list order.
    pub lists: Vec<(String, usize)>,
    /// Tags on open items with their open count, sorted by tag.
    pub tags: Vec<(String, usize)>,
}

pub fn task_board_counts(lists: &[TaskList], inbox_path: &str, now_ms: i64) -> TaskBoardCounts {
    let count = |id| task_rows(lists, &TaskBoardView::Smart(id), inbox_path, now_ms).len();
    let mut tags: Vec<(String, usize)> = Vec::new();
    for list in lists {
        for item in list.items.iter().filter(|i| i.status.is_open()) {
            for tag in &item.tags {
                match tags.iter_mut().find(|(t, _)| t == tag) {
                    Some((_, n)) => *n += 1,
                    None => tags.push((tag.clone(), 1)),
                }
            }
        }
    }
    tags.sort_by(|a, b| name_cmp(&a.0, &b.0));
    TaskBoardCounts {
        smart: SmartCounts {
            today: count(TaskSmartView::Today),
            week: count(TaskSmartView::Week),
            inbox: count(TaskSmartView::Inbox),
        },
        lists: lists
            .iter()
            .map(|l| {
                (
                    l.path.clone(),
                    l.items.iter().filter(|i| i.status.is_open()).count(),
                )
            })
            .collect(),
        tags,
    }
}

/// Row due text: "14:00" today, "Tomorrow", "Nov 14 09:30"; `None` when undated.
pub fn task_due_label(item: &TodoItem, now_ms: i64) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let due = item.due_date.as_deref()?;
    let today = local_date_string(now_ms);
    let day = if due == today {
        "Today".to_string()
    } else if due == add_days(&today, 1) {
        "Tomorrow".to_string()
    } else {
        let mut parts = due.split('-').skip(1);
        let month: usize = parts.next().and_then(|m| m.parse().ok()).unwrap_or(1);
        let day: u32 = parts.next().and_then(|d| d.parse().ok()).unwrap_or(1);
        format!("{} {day}", MONTHS[month.clamp(1, 12) - 1])
    };
    Some(match item.due_time.as_deref() {
        None => day,
        Some(time) if day == "Today" => time.to_string(),
        Some(time) => format!("{day} {time}"),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskBucket {
    Overdue,
    Today,
    Tomorrow,
    Later,
    None,
}

impl TaskBucket {
    pub fn label(self) -> &'static str {
        match self {
            Self::Overdue => "Overdue",
            Self::Today => "Today",
            Self::Tomorrow => "Tomorrow",
            Self::Later => "Later",
            Self::None => "No date",
        }
    }
}

const BUCKET_ORDER: [TaskBucket; 5] = [
    TaskBucket::Overdue,
    TaskBucket::Today,
    TaskBucket::Tomorrow,
    TaskBucket::Later,
    TaskBucket::None,
];

/// The due bucket of an item: by local calendar date, so a time of day never changes it.
pub fn task_bucket(item: &TodoItem, now_ms: i64) -> TaskBucket {
    let Some(due) = item.due_date.as_deref() else {
        return TaskBucket::None;
    };
    let today = local_date_string(now_ms);
    if due < today.as_str() {
        TaskBucket::Overdue
    } else if due == today {
        TaskBucket::Today
    } else if due == add_days(&today, 1) {
        TaskBucket::Tomorrow
    } else {
        TaskBucket::Later
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskGroup<'a> {
    pub bucket: TaskBucket,
    pub label: &'static str,
    pub rows: Vec<TaskRow<'a>>,
}

/// Rows split into due buckets in display order; empty buckets are left out, row order is kept.
pub fn group_task_rows<'a>(rows: &[TaskRow<'a>], now_ms: i64) -> Vec<TaskGroup<'a>> {
    BUCKET_ORDER
        .into_iter()
        .map(|bucket| TaskGroup {
            bucket,
            label: bucket.label(),
            rows: rows
                .iter()
                .filter(|r| task_bucket(&r.item, now_ms) == bucket)
                .cloned()
                .collect(),
        })
        .filter(|g| !g.rows.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::todos::{TodoStatus, parse_todos};
    use super::*;
    use jiff::{civil::Date, tz::TimeZone};

    const INBOX: &str = "kh/inbox.todos.md";

    /// Thursday 2026-11-12, noon local.
    fn now() -> i64 {
        "2026-11-12"
            .parse::<Date>()
            .unwrap()
            .at(12, 0, 0, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    struct P<'a> {
        due: Option<&'a str>,
        time: Option<&'a str>,
        status: TodoStatus,
        tags: &'a [&'a str],
        updated: Option<u64>,
    }

    fn p<'a>() -> P<'a> {
        P {
            due: None,
            time: None,
            status: TodoStatus::Backlog,
            tags: &[],
            updated: None,
        }
    }

    fn todo(id: &str, q: P) -> TodoItem {
        let mut item = parse_todos("- [ ] x\n").items.remove(0);
        item.id = id.into();
        item.text = id.into();
        item.status = q.status;
        item.due_date = q.due.map(str::to_string);
        item.due_time = q.time.map(str::to_string);
        item.tags = q.tags.iter().map(|t| t.to_string()).collect();
        item.updated_at = q.updated;
        item
    }

    fn lists() -> Vec<TaskList> {
        vec![
            TaskList {
                path: INBOX.into(),
                name: "Inbox".into(),
                color: None,
                items: vec![
                    todo(
                        "old",
                        P {
                            due: Some("2026-11-01"),
                            tags: &["home"],
                            ..p()
                        },
                    ),
                    todo(
                        "today-late",
                        P {
                            due: Some("2026-11-12"),
                            time: Some("18:00"),
                            ..p()
                        },
                    ),
                    todo(
                        "undated",
                        P {
                            tags: &["home", "errand"],
                            ..p()
                        },
                    ),
                ],
            },
            TaskList {
                path: "kh/work.todos.md".into(),
                name: "work".into(),
                color: None,
                items: vec![
                    todo(
                        "tomorrow",
                        P {
                            due: Some("2026-11-13"),
                            ..p()
                        },
                    ),
                    todo(
                        "day7",
                        P {
                            due: Some("2026-11-18"),
                            tags: &["home"],
                            ..p()
                        },
                    ),
                    todo(
                        "day8",
                        P {
                            due: Some("2026-11-19"),
                            ..p()
                        },
                    ),
                    todo(
                        "passed",
                        P {
                            due: Some("2026-11-12"),
                            time: Some("09:00"),
                            ..p()
                        },
                    ),
                    todo(
                        "done1",
                        P {
                            status: TodoStatus::Done,
                            updated: Some(1),
                            tags: &["home"],
                            ..p()
                        },
                    ),
                    todo(
                        "done2",
                        P {
                            status: TodoStatus::Done,
                            updated: Some(2),
                            ..p()
                        },
                    ),
                    todo(
                        "nope",
                        P {
                            status: TodoStatus::Rejected,
                            due: Some("2026-11-12"),
                            ..p()
                        },
                    ),
                ],
            },
        ]
    }

    fn ids(rows: &[TaskRow]) -> Vec<String> {
        rows.iter().map(|r| r.item.id.clone()).collect()
    }

    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }

    fn smart(id: TaskSmartView) -> TaskBoardView {
        TaskBoardView::Smart(id)
    }

    #[test]
    fn today_holds_overdue_and_due_today_items() {
        let l = lists();
        let r = task_rows(&l, &smart(TaskSmartView::Today), INBOX, now());
        assert_eq!(sorted(ids(&r)), ["old", "passed", "today-late"]);
    }

    #[test]
    fn next_7_days_runs_from_overdue_through_day_7_open_only() {
        let l = lists();
        let r = task_rows(&l, &smart(TaskSmartView::Week), INBOX, now());
        assert_eq!(
            sorted(ids(&r)),
            ["day7", "old", "passed", "today-late", "tomorrow"]
        );
    }

    #[test]
    fn inbox_list_and_tag_views_show_open_items() {
        let l = lists();
        let r = |v| ids(&task_rows(&l, &v, INBOX, now()));
        assert_eq!(
            r(smart(TaskSmartView::Inbox)),
            ["old", "today-late", "undated"]
        );
        assert_eq!(
            r(TaskBoardView::List("kh/work.todos.md".into())),
            ["tomorrow", "day7", "day8", "passed"]
        );
        assert_eq!(
            r(TaskBoardView::Tag("home".into())),
            ["old", "undated", "day7"]
        );
    }

    #[test]
    fn completed_lists_done_items_most_recent_first() {
        let l = lists();
        let r = task_rows(&l, &smart(TaskSmartView::Completed), INBOX, now());
        assert_eq!(ids(&r), ["done2", "done1"]);
    }

    #[test]
    fn sorts_by_due_or_by_list_then_due() {
        let l = lists();
        let all = task_rows(&l, &TaskBoardView::Tag("home".into()), INBOX, now());
        assert_eq!(
            ids(&sort_task_rows(&all, TaskSort::Due)),
            ["old", "day7", "undated"]
        );
        assert_eq!(
            ids(&sort_task_rows(&all, TaskSort::List)),
            ["old", "undated", "day7"]
        );
    }

    #[test]
    fn counts_smart_lists_open_items_per_list_and_tags() {
        let l = lists();
        assert_eq!(
            task_board_counts(&l, INBOX, now()),
            TaskBoardCounts {
                smart: SmartCounts {
                    today: 3,
                    week: 5,
                    inbox: 3
                },
                lists: vec![(INBOX.to_string(), 3), ("kh/work.todos.md".to_string(), 4)],
                tags: vec![("errand".to_string(), 1), ("home".to_string(), 3)],
            }
        );
    }

    #[test]
    fn names_lists_by_file_the_inbox_as_inbox() {
        assert_eq!(task_list_name(INBOX, INBOX), "Inbox");
        assert_eq!(task_list_name("kh/projects/site.todos.md", INBOX), "site");
        assert_eq!(inbox_path_for("kh"), INBOX);
    }

    #[test]
    fn labels_due_dates_relative_to_today() {
        let label = |due, time| task_due_label(&todo("a", P { due, time, ..p() }), now());
        assert_eq!(
            label(Some("2026-11-12"), Some("18:00")).as_deref(),
            Some("18:00")
        );
        assert_eq!(label(Some("2026-11-12"), None).as_deref(), Some("Today"));
        assert_eq!(label(Some("2026-11-13"), None).as_deref(), Some("Tomorrow"));
        assert_eq!(
            label(Some("2026-11-20"), Some("09:30")).as_deref(),
            Some("Nov 20 09:30")
        );
        assert_eq!(label(None, None), None);
    }

    #[test]
    fn buckets_by_local_date_ignoring_time_of_day() {
        let b = |due, time| task_bucket(&todo("a", P { due, time, ..p() }), now());
        assert_eq!(b(Some("2026-11-11"), None), TaskBucket::Overdue);
        assert_eq!(b(Some("2026-11-12"), Some("01:00")), TaskBucket::Today);
        assert_eq!(b(Some("2026-11-13"), None), TaskBucket::Tomorrow);
        assert_eq!(b(Some("2026-11-14"), None), TaskBucket::Later);
        assert_eq!(b(None, None), TaskBucket::None);
    }

    #[test]
    fn groups_in_display_order_skipping_empty_buckets() {
        let l = lists();
        let r = task_rows(&l[..1], &TaskBoardView::List(INBOX.into()), INBOX, now());
        let groups = group_task_rows(&r, now());
        let labels: Vec<_> = groups.iter().map(|g| g.label).collect();
        assert_eq!(labels, ["Overdue", "Today", "No date"]);
        assert_eq!(ids(&groups[2].rows), ["undated"]);
        assert!(group_task_rows(&[], now()).is_empty());
    }
}
