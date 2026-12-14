//! Pure board filtering and ordering shared by the console kanban and the mobile board. Port of
//! REF formats `todo_board` (`todo-board.ts`). Owner: A1 (docs/plans/kh-cli-plan.md section 7).
//!
//! Time is injected (`now_ms`, Unix ms). Sorts return new vectors and never touch the input.

use jiff::Timestamp;

use super::todos::{
    DueStatus, TodoData, TodoItem, TodoStatus, compare_item_due, due_status, max_priority_rank,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueFilter {
    All,
    Overdue,
    Today,
    HasDue,
}

impl DueFilter {
    pub fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Overdue => "overdue",
            Self::Today => "today",
            Self::HasDue => "has-due",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All due dates",
            Self::Overdue => "Overdue",
            Self::Today => "Due today",
            Self::HasDue => "Has due date",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [Self::All, Self::Overdue, Self::Today, Self::HasDue]
            .into_iter()
            .find(|f| f.id() == id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardSort {
    Newest,
    Due,
}

pub fn matches_due_filter(item: &TodoItem, filter: DueFilter, now_ms: i64) -> bool {
    match filter {
        DueFilter::All => true,
        DueFilter::HasDue => item.due_date.is_some(),
        DueFilter::Overdue => due_status(item, now_ms) == Some(DueStatus::Overdue),
        DueFilter::Today => due_status(item, now_ms) == Some(DueStatus::Today),
    }
}

/// Anything that wraps a todo item (REF's `{ item: TodoItem }` rows).
pub trait HasItem {
    fn item(&self) -> &TodoItem;
}

impl HasItem for TodoItem {
    fn item(&self) -> &TodoItem {
        self
    }
}

/// Stable sort by due date (undated last); the input is not mutated.
pub fn sort_by_due<T: HasItem + Clone>(items: &[T]) -> Vec<T> {
    let mut out = items.to_vec();
    out.sort_by(|a, b| compare_item_due(a.item(), b.item()));
    out
}

/// Newest first by creation time (undated last); the input is not mutated.
pub fn sort_by_newest<T: HasItem + Clone>(items: &[T]) -> Vec<T> {
    let mut out = items.to_vec();
    let created = |t: &T| t.item().created_at.clone().unwrap_or_default();
    out.sort_by_key(|t| std::cmp::Reverse(created(t)));
    out
}

/// Text, tag or milestone id contains the query; an empty query matches everything.
pub fn matches_board_search(item: &TodoItem, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    q.is_empty()
        || item.text.to_lowercase().contains(&q)
        || item.tags.iter().any(|t| t.to_lowercase().contains(&q))
        || item
            .milestone_id
            .as_deref()
            .is_some_and(|m| m.to_lowercase().contains(&q))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamMode {
    Active,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamSort {
    Count,
    Newest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamFile {
    pub path: String,
    pub data: TodoData,
}

/// A stream item with its position in `data.items`, which edits need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamRow<'a> {
    pub item: &'a TodoItem,
    pub index: usize,
}

impl HasItem for StreamRow<'_> {
    fn item(&self) -> &TodoItem {
        self.item
    }
}

/// Items shown in a stream: open ones for `Active`, done/rejected for `Closed`, filtered by the
/// query on text and tags.
pub fn stream_items<'a>(data: &'a TodoData, mode: StreamMode, query: &str) -> Vec<StreamRow<'a>> {
    let q = query.trim().to_lowercase();
    data.items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.status.is_open() == (mode == StreamMode::Active))
        .filter(|(_, item)| {
            q.is_empty()
                || item.text.to_lowercase().contains(&q)
                || item.tags.iter().any(|t| t.to_lowercase().contains(&q))
        })
        .map(|(index, item)| StreamRow { item, index })
        .collect()
}

/// Streams holding a higher visible priority always lead; `sort` orders within a rank (count or
/// newest creation time, larger first, then path).
pub fn sort_streams<'a>(
    files: &'a [StreamFile],
    sort: StreamSort,
    mode: StreamMode,
    query: &str,
) -> Vec<&'a StreamFile> {
    let mut keyed: Vec<(&StreamFile, (usize, String), u8)> = files
        .iter()
        .map(|f| {
            let rows = stream_items(&f.data, mode, query);
            let key = match sort {
                StreamSort::Count => (rows.len(), String::new()),
                StreamSort::Newest => (
                    0,
                    rows.iter()
                        .filter_map(|r| r.item.created_at.clone())
                        .max()
                        .unwrap_or_default(),
                ),
            };
            let items: Vec<TodoItem> = rows.iter().map(|r| r.item.clone()).collect();
            (f, key, max_priority_rank(&items))
        })
        .collect();
    keyed.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.0.path.cmp(&b.0.path))
    });
    keyed.into_iter().map(|(f, _, _)| f).collect()
}

/// Lays `files` out in a previously frozen `order` (paths), so status edits never reshuffle tiles
/// under the user's cursor. Paths not in `order` follow in the given order.
pub fn keep_order<'a>(files: &'a [StreamFile], order: &[String]) -> Vec<&'a StreamFile> {
    let pos = |f: &StreamFile| order.iter().position(|p| *p == f.path);
    let mut known: Vec<&StreamFile> = files.iter().filter(|f| pos(f).is_some()).collect();
    known.sort_by_key(|f| pos(f));
    known.extend(files.iter().filter(|f| pos(f).is_none()));
    known
}

/// The other statuses an item can move to.
pub fn actions_for(status: TodoStatus) -> Vec<TodoStatus> {
    [
        TodoStatus::Backlog,
        TodoStatus::InProgress,
        TodoStatus::Done,
        TodoStatus::Rejected,
    ]
    .into_iter()
    .filter(|s| *s != status)
    .collect()
}

pub const TWO_WEEKS_MS: i64 = 14 * 24 * 60 * 60 * 1000;

/// Touched within two weeks; an item with no usable timestamp always counts as recent.
pub fn is_recent(item: &TodoItem, now_ms: i64) -> bool {
    let ts = match item.updated_at {
        Some(ms) => i64::try_from(ms).ok(),
        None => item
            .created_at
            .as_deref()
            .and_then(|c| c.parse::<Timestamp>().ok())
            .map(Timestamp::as_millisecond),
    };
    match ts {
        None | Some(0) => true,
        Some(ts) => ts >= now_ms - TWO_WEEKS_MS,
    }
}

/// The console's per-column "2W" filter; `recent_only` false keeps everything.
pub fn filter_recent<T: HasItem + Clone>(items: &[T], recent_only: bool, now_ms: i64) -> Vec<T> {
    items
        .iter()
        .filter(|a| !recent_only || is_recent(a.item(), now_ms))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::todos::{TodoPriority, parse_todos};
    use super::*;
    use jiff::{civil::Date, tz::TimeZone};

    fn local(date: &str) -> i64 {
        date.parse::<Date>()
            .unwrap()
            .at(12, 0, 0, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    fn todo() -> TodoItem {
        let mut item = parse_todos("- [ ] t\n").items.remove(0);
        item.id = "x".into();
        item
    }

    fn with(f: impl FnOnce(&mut TodoItem)) -> TodoItem {
        let mut t = todo();
        f(&mut t);
        t
    }

    fn item(
        text: &str,
        status: TodoStatus,
        created: Option<&str>,
        tags: &[&str],
        priority: Option<TodoPriority>,
    ) -> TodoItem {
        with(|t| {
            t.text = text.into();
            t.status = status;
            t.created_at = created.map(str::to_string);
            t.tags = tags.iter().map(|s| s.to_string()).collect();
            t.priority = priority;
        })
    }

    fn data(items: Vec<TodoItem>) -> TodoData {
        TodoData {
            items,
            ..TodoData::default()
        }
    }

    fn due(date: Option<&str>) -> TodoItem {
        with(|t| t.due_date = date.map(str::to_string))
    }

    #[test]
    fn filters_by_due_state() {
        let now = local("2026-11-08");
        let all = [
            due(Some("2026-11-01")),
            due(Some("2026-11-08")),
            due(Some("2026-12-01")),
            due(None),
        ];
        let pick = |f| -> Vec<usize> {
            (0..4)
                .filter(|i| matches_due_filter(&all[*i], f, now))
                .collect()
        };
        assert_eq!(pick(DueFilter::All).len(), 4);
        assert_eq!(pick(DueFilter::Overdue), [0]);
        assert_eq!(pick(DueFilter::Today), [1]);
        assert_eq!(pick(DueFilter::HasDue), [0, 1, 2]);
        assert_eq!(DueFilter::from_id("has-due"), Some(DueFilter::HasDue));
    }

    #[test]
    fn sort_by_due_puts_undated_last_and_does_not_mutate() {
        let named = |id: &str, d: Option<&str>| {
            with(|t| {
                t.id = id.into();
                t.due_date = d.map(str::to_string);
            })
        };
        let input = vec![
            named("none", None),
            named("late", Some("2026-12-01")),
            named("soon", Some("2026-11-10")),
        ];
        let ids: Vec<_> = sort_by_due(&input).into_iter().map(|t| t.id).collect();
        assert_eq!(ids, ["soon", "late", "none"]);
        assert_eq!(input[0].id, "none");
    }

    #[test]
    fn sort_by_newest_orders_by_creation_time_newest_first() {
        let named = |id: &str, c: Option<&str>| {
            with(|t| {
                t.id = id.into();
                t.created_at = c.map(str::to_string);
            })
        };
        let input = vec![
            named("old", Some("2026-01-01T00:00:00Z")),
            named("undated", None),
            named("new", Some("2026-06-01T00:00:00Z")),
        ];
        let ids: Vec<_> = sort_by_newest(&input).into_iter().map(|t| t.id).collect();
        assert_eq!(ids, ["new", "old", "undated"]);
    }

    #[test]
    fn board_search_matches_text_tag_and_milestone_ignoring_case_and_blanks() {
        let t = with(|t| {
            t.text = "Write Docs".into();
            t.tags = vec!["Work".into()];
            t.milestone_id = Some("v2".into());
        });
        for q in ["  ", "docs", "wor", "V2"] {
            assert!(matches_board_search(&t, q), "{q}");
        }
        assert!(!matches_board_search(&t, "nope"));
    }

    fn streams_data() -> TodoData {
        data(vec![
            item("a", TodoStatus::Done, None, &[], None),
            item("b", TodoStatus::Backlog, None, &[], None),
            item("c", TodoStatus::InProgress, None, &[], None),
            item("Beta", TodoStatus::Backlog, None, &["Work"], None),
        ])
    }

    #[test]
    fn stream_items_keep_the_mode_and_query_with_source_indexes() {
        let d = streams_data();
        let idx = |m, q| -> Vec<usize> { stream_items(&d, m, q).iter().map(|r| r.index).collect() };
        assert_eq!(idx(StreamMode::Active, ""), [1, 2, 3]);
        assert_eq!(idx(StreamMode::Closed, ""), [0]);
        let work = stream_items(&d, StreamMode::Active, "work");
        assert_eq!(
            work.iter()
                .map(|r| r.item.text.as_str())
                .collect::<Vec<_>>(),
            ["Beta"]
        );
    }

    #[test]
    fn sort_streams_leads_with_priority_then_count_or_newest() {
        let b = TodoStatus::Backlog;
        let file = |path: &str, items| StreamFile {
            path: path.into(),
            data: data(items),
        };
        let files = [
            file(
                "many",
                vec![item("1", b, None, &[], None), item("2", b, None, &[], None)],
            ),
            file(
                "fresh",
                vec![item("1", b, Some("2026-05-01T00:00:00Z"), &[], None)],
            ),
            file(
                "urgent",
                vec![item("1", b, None, &[], Some(TodoPriority::High))],
            ),
        ];
        let paths = |v: Vec<&StreamFile>| v.into_iter().map(|f| f.path.clone()).collect::<Vec<_>>();
        assert_eq!(
            paths(sort_streams(
                &files,
                StreamSort::Count,
                StreamMode::Active,
                ""
            )),
            ["urgent", "many", "fresh"]
        );
        assert_eq!(
            paths(sort_streams(
                &files[..2],
                StreamSort::Newest,
                StreamMode::Active,
                ""
            )),
            ["fresh", "many"]
        );
    }

    #[test]
    fn actions_for_lists_the_other_statuses() {
        assert_eq!(
            actions_for(TodoStatus::Done),
            [
                TodoStatus::Backlog,
                TodoStatus::InProgress,
                TodoStatus::Rejected
            ]
        );
    }

    #[test]
    fn filter_recent_drops_old_items_but_keeps_ones_without_a_timestamp() {
        let now = Timestamp::from_second(1_794_000_000)
            .unwrap()
            .as_millisecond();
        let named = |id: &str, upd: Option<u64>, created: Option<&str>| {
            with(|t| {
                t.id = id.into();
                t.updated_at = upd;
                t.created_at = created.map(str::to_string);
            })
        };
        let day = 86_400_000u64;
        let rows = vec![
            named("fresh", Some(now as u64 - 1000), None),
            named("stale", Some(now as u64 - 30 * day), None),
            named("old-created", None, Some("2026-01-01T00:00:00Z")),
            named("none", None, None),
        ];
        let ids = |v: Vec<TodoItem>| v.into_iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(
            ids(filter_recent(&rows, true, now)),
            vec!["fresh".to_string(), "none".to_string()]
        );
        assert_eq!(filter_recent(&rows, false, now).len(), 4);
    }

    #[test]
    fn keep_order_keeps_the_frozen_order_appends_unknown_paths_drops_missing_ones() {
        let f = |p: &str| StreamFile {
            path: p.into(),
            data: TodoData::default(),
        };
        let files = [f("new.md"), f("b.md"), f("a.md")];
        let order = ["a.md", "gone.md", "b.md"].map(String::from);
        let paths: Vec<_> = keep_order(&files, &order)
            .iter()
            .map(|f| f.path.clone())
            .collect();
        assert_eq!(paths, ["a.md", "b.md", "new.md"]);
    }
}
