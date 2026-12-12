//! Date-based views over one todo list. Port of REF formats `todo_views` (`todo-views.ts`).
//! Owner: A1 (docs/plans/kh-cli-plan.md section 7).
//!
//! Time is injected (`now_ms`, Unix ms); the local day comes from the system time zone.

use jiff::civil::Date;

use super::reschedule::{WEEK_OFFSETS, WeekOffset, add_local_days};
use super::todos::{DueStatus, TodoItem, compare_item_due, due_status, local_date_string};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoView {
    Today,
    Tomorrow,
    Week,
    All,
}

pub const TODO_VIEWS: [TodoView; 4] = [
    TodoView::Today,
    TodoView::Tomorrow,
    TodoView::Week,
    TodoView::All,
];

impl TodoView {
    pub fn id(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Tomorrow => "tomorrow",
            Self::Week => "week",
            Self::All => "all",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Tomorrow => "Tomorrow",
            Self::Week => "Next 7 days",
            Self::All => "All",
        }
    }

    /// REF `isTodoView`: `None` for anything but the four ids.
    pub fn from_id(id: &str) -> Option<Self> {
        TODO_VIEWS.into_iter().find(|v| v.id() == id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueQuickPick {
    Today,
    Tomorrow,
    NextWeek,
    Week(WeekOffset),
}

impl DueQuickPick {
    pub fn id(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Tomorrow => "tomorrow",
            Self::NextWeek => "next-week",
            Self::Week(w) => w.id(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Tomorrow => "Tomorrow",
            Self::NextWeek => "Next week",
            Self::Week(w) => w.label(),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        DUE_QUICK_PICKS.into_iter().find(|p| p.id() == id)
    }
}

/// Every quick pick, in REF label order.
pub const DUE_QUICK_PICKS: [DueQuickPick; 6] = [
    DueQuickPick::Today,
    DueQuickPick::Tomorrow,
    DueQuickPick::NextWeek,
    DueQuickPick::Week(WEEK_OFFSETS[0]),
    DueQuickPick::Week(WEEK_OFFSETS[1]),
    DueQuickPick::Week(WEEK_OFFSETS[2]),
];

/// `YYYY-MM-DD` shifted by whole local days.
pub fn add_days(date: &str, days: i64) -> String {
    add_local_days(date, days)
}

/// The local date a quick pick stands for; "next week" is the next Monday.
pub fn due_quick_pick(pick: DueQuickPick, now_ms: i64) -> String {
    let today = local_date_string(now_ms);
    match pick {
        DueQuickPick::Today => today,
        DueQuickPick::Tomorrow => add_days(&today, 1),
        DueQuickPick::Week(w) => add_days(&today, w.days()),
        DueQuickPick::NextWeek => {
            let weekday = today
                .parse::<Date>()
                .map(|d| i64::from(d.weekday().to_sunday_zero_offset()))
                .unwrap_or(0);
            let days = (8 - weekday) % 7;
            add_days(&today, if days == 0 { 7 } else { days })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoViewSection {
    /// `overdue`, `today`, `all` or a `YYYY-MM-DD` for one day of the week view.
    pub key: String,
    pub label: String,
    /// Overdue sections get a warning style.
    pub overdue: bool,
    pub items: Vec<TodoItem>,
}

fn by_due(mut items: Vec<TodoItem>) -> Vec<TodoItem> {
    items.sort_by(compare_item_due);
    items
}

fn day_label(date: &str, today: &str) -> String {
    const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    if date == today {
        return "Today".to_string();
    }
    if date == add_days(today, 1) {
        return "Tomorrow".to_string();
    }
    match date.parse::<Date>() {
        Ok(d) => format!(
            "{}, {} {}",
            WEEKDAYS[usize::from(d.weekday().to_sunday_zero_offset().unsigned_abs())],
            MONTHS[usize::from(d.month().unsigned_abs()) - 1],
            d.day()
        ),
        Err(_) => date.to_string(),
    }
}

/// The items a view shows, in sections without empty ones. Dated views list open items only;
/// Today puts everything past due (earlier dates and passed times today) first, under Overdue.
/// All keeps every item in file order.
pub fn todo_view_sections(items: &[TodoItem], view: TodoView, now_ms: i64) -> Vec<TodoViewSection> {
    if view == TodoView::All {
        return if items.is_empty() {
            Vec::new()
        } else {
            vec![TodoViewSection {
                key: "all".into(),
                label: "All".into(),
                overdue: false,
                items: items.to_vec(),
            }]
        };
    }
    let today = local_date_string(now_ms);
    let open: Vec<TodoItem> = items
        .iter()
        .filter(|i| i.status.is_open())
        .cloned()
        .collect();
    match view {
        TodoView::Today => {
            let pick = |want| {
                by_due(
                    open.iter()
                        .filter(|i| due_status(i, now_ms) == Some(want))
                        .cloned()
                        .collect(),
                )
            };
            [
                ("overdue", "Overdue", true, pick(DueStatus::Overdue)),
                ("today", "Today", false, pick(DueStatus::Today)),
            ]
            .into_iter()
            .filter(|(_, _, _, items)| !items.is_empty())
            .map(|(key, label, overdue, items)| TodoViewSection {
                key: key.into(),
                label: label.into(),
                overdue,
                items,
            })
            .collect()
        }
        TodoView::Tomorrow => {
            let date = add_days(&today, 1);
            let due = by_due(
                open.into_iter()
                    .filter(|i| i.due_date.as_deref() == Some(date.as_str()))
                    .collect(),
            );
            if due.is_empty() {
                Vec::new()
            } else {
                vec![TodoViewSection {
                    key: date,
                    label: "Tomorrow".into(),
                    overdue: false,
                    items: due,
                }]
            }
        }
        _ => {
            let last = add_days(&today, 6);
            let mut sections: Vec<TodoViewSection> = Vec::new();
            for item in by_due(open) {
                let Some(date) = item.due_date.clone() else {
                    continue;
                };
                if date < today || date > last {
                    continue;
                }
                match sections.iter_mut().find(|s| s.key == date) {
                    Some(section) => section.items.push(item),
                    None => sections.push(TodoViewSection {
                        label: day_label(&date, &today),
                        key: date,
                        overdue: false,
                        items: vec![item],
                    }),
                }
            }
            sections
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TodoViewCounts {
    pub today: usize,
    pub tomorrow: usize,
    pub week: usize,
    pub all: usize,
}

/// Items per view; All counts open items, like the list header.
pub fn todo_view_counts(items: &[TodoItem], now_ms: i64) -> TodoViewCounts {
    let count = |view| {
        todo_view_sections(items, view, now_ms)
            .iter()
            .map(|s| s.items.len())
            .sum()
    };
    TodoViewCounts {
        today: count(TodoView::Today),
        tomorrow: count(TodoView::Tomorrow),
        week: count(TodoView::Week),
        all: items.iter().filter(|i| i.status.is_open()).count(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::todos::{TodoStatus, parse_todos};
    use super::*;
    use jiff::tz::TimeZone;

    fn at(date: &str, time: (i8, i8)) -> i64 {
        date.parse::<Date>()
            .unwrap()
            .at(time.0, time.1, 0, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    /// Thursday 2026-11-12, noon local.
    fn now() -> i64 {
        at("2026-11-12", (12, 0))
    }

    fn todo(id: &str, due: Option<&str>, time: Option<&str>, status: TodoStatus) -> TodoItem {
        let mut item = parse_todos("- [ ] x\n").items.remove(0);
        item.id = id.into();
        item.text = id.into();
        item.status = status;
        item.due_date = due.map(str::to_string);
        item.due_time = time.map(str::to_string);
        item
    }

    fn items() -> Vec<TodoItem> {
        let b = TodoStatus::Backlog;
        vec![
            todo("old", Some("2026-11-01"), None, b),
            todo("earlier-today", Some("2026-11-12"), Some("09:00"), b),
            todo("today", Some("2026-11-12"), None, b),
            todo("tomorrow", Some("2026-11-13"), None, b),
            todo("day7", Some("2026-11-18"), None, b),
            todo("day8", Some("2026-11-19"), None, b),
            todo("undated", None, None, b),
            todo("done-today", Some("2026-11-12"), None, TodoStatus::Done),
            todo(
                "rejected-old",
                Some("2026-11-01"),
                None,
                TodoStatus::Rejected,
            ),
        ]
    }

    fn ids(items: &[TodoItem]) -> Vec<&str> {
        items.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn add_days_crosses_month_and_year_boundaries() {
        assert_eq!(add_days("2026-11-30", 1), "2026-12-01");
        assert_eq!(add_days("2026-12-31", 1), "2027-01-01");
        assert_eq!(add_days("2026-03-01", -1), "2026-02-28");
    }

    #[test]
    fn due_quick_pick_maps_to_local_dates() {
        assert_eq!(due_quick_pick(DueQuickPick::Today, now()), "2026-11-12");
        assert_eq!(due_quick_pick(DueQuickPick::Tomorrow, now()), "2026-11-13");
        assert_eq!(due_quick_pick(DueQuickPick::NextWeek, now()), "2026-11-16");
        let monday = at("2026-11-16", (8, 0));
        assert_eq!(due_quick_pick(DueQuickPick::NextWeek, monday), "2026-11-23");
    }

    #[test]
    fn week_offsets_add_14_28_84_days_with_labels() {
        let w = |o| due_quick_pick(DueQuickPick::Week(o), now());
        assert_eq!(w(WeekOffset::Plus2Weeks), "2026-11-26");
        assert_eq!(w(WeekOffset::Plus4Weeks), "2026-12-10");
        assert_eq!(w(WeekOffset::Plus12Weeks), "2027-02-04");
        let labels: Vec<_> = DUE_QUICK_PICKS[3..].iter().map(|p| p.label()).collect();
        assert_eq!(labels, ["+2 weeks", "+4 weeks", "+12 weeks"]);
        assert_eq!(
            DueQuickPick::from_id("next-week"),
            Some(DueQuickPick::NextWeek)
        );
    }

    #[test]
    fn today_has_an_overdue_section_then_due_today() {
        let s = todo_view_sections(&items(), TodoView::Today, now());
        let keys: Vec<_> = s.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(keys, ["overdue", "today"]);
        assert!(s[0].overdue && !s[1].overdue);
        assert_eq!(ids(&s[0].items), ["old", "earlier-today"]);
        assert_eq!(ids(&s[1].items), ["today"]);
    }

    #[test]
    fn today_has_no_empty_sections() {
        let one = [todo("a", Some("2026-11-12"), None, TodoStatus::Backlog)];
        assert_eq!(todo_view_sections(&one, TodoView::Today, now()).len(), 1);
        assert!(todo_view_sections(&[], TodoView::Today, now()).is_empty());
    }

    #[test]
    fn tomorrow_shows_only_open_items_due_tomorrow() {
        let s = todo_view_sections(&items(), TodoView::Tomorrow, now());
        assert_eq!(s.len(), 1);
        assert_eq!(ids(&s[0].items), ["tomorrow"]);
    }

    #[test]
    fn week_has_one_section_per_day_from_today_without_overdue() {
        let s = todo_view_sections(&items(), TodoView::Week, now());
        let keys: Vec<_> = s.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(keys, ["2026-11-12", "2026-11-13", "2026-11-18"]);
        let labels: Vec<_> = s.iter().map(|x| x.label.as_str()).collect();
        assert_eq!(labels, ["Today", "Tomorrow", "Wed, Nov 18"]);
        assert_eq!(ids(&s[0].items), ["earlier-today", "today"]);
    }

    #[test]
    fn all_is_one_section_with_every_item_in_file_order() {
        let all = items();
        let s = todo_view_sections(&all, TodoView::All, now());
        assert_eq!(s.len(), 1);
        assert_eq!(ids(&s[0].items), ids(&all));
    }

    #[test]
    fn counts_open_items_per_view() {
        assert_eq!(
            todo_view_counts(&items(), now()),
            TodoViewCounts {
                today: 3,
                tomorrow: 1,
                week: 4,
                all: 7
            }
        );
    }

    #[test]
    fn view_ids_are_known_only() {
        assert_eq!(TodoView::from_id("week"), Some(TodoView::Week));
        assert_eq!(TodoView::from_id("later"), None);
        assert_eq!(TodoView::Week.label(), "Next 7 days");
    }
}
