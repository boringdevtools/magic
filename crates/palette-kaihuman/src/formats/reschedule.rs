//! Quick due-date options (reschedule menus, quick-due chips). Port of REF formats `reschedule`.
//! Owner: A1 (docs/plans/kh-cli-plan.md section 7).
//!
//! Dates are local calendar days (`YYYY-MM-DD`); `now` is Unix ms and the local day comes from the
//! system time zone. Calendar arithmetic never goes through a duration, so DST never moves a day.

use jiff::{Span, civil::Date};

use super::todos::{TodoDue, local_date_string};

/// Whole-week offsets shared by every quick-due list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeekOffset {
    Plus2Weeks,
    Plus4Weeks,
    Plus12Weeks,
}

/// `+2 weeks`, `+4 weeks`, `+12 weeks`.
pub const WEEK_OFFSETS: [WeekOffset; 3] = [
    WeekOffset::Plus2Weeks,
    WeekOffset::Plus4Weeks,
    WeekOffset::Plus12Weeks,
];

impl WeekOffset {
    pub fn id(self) -> &'static str {
        match self {
            Self::Plus2Weeks => "plus-2-weeks",
            Self::Plus4Weeks => "plus-4-weeks",
            Self::Plus12Weeks => "plus-12-weeks",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Plus2Weeks => "+2 weeks",
            Self::Plus4Weeks => "+4 weeks",
            Self::Plus12Weeks => "+12 weeks",
        }
    }

    pub fn days(self) -> i64 {
        match self {
            Self::Plus2Weeks => 14,
            Self::Plus4Weeks => 28,
            Self::Plus12Weeks => 84,
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        WEEK_OFFSETS.into_iter().find(|w| w.id() == id)
    }
}

/// Days of a week offset (REF `weekOffsetDays`).
pub fn week_offset_days(offset: WeekOffset) -> i64 {
    offset.days()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RescheduleOption {
    Today,
    Tomorrow,
    DayAfter,
    Saturday,
    Monday,
    Week(WeekOffset),
}

impl RescheduleOption {
    pub fn id(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Tomorrow => "tomorrow",
            Self::DayAfter => "day-after",
            Self::Saturday => "saturday",
            Self::Monday => "monday",
            Self::Week(w) => w.id(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Tomorrow => "Tomorrow",
            Self::DayAfter => "Day after tomorrow",
            Self::Saturday => "Next Saturday",
            Self::Monday => "Next Monday",
            Self::Week(w) => w.label(),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        QUICK_DUE_OPTIONS
            .into_iter()
            .chain(RESCHEDULE_OPTIONS)
            .find(|o| o.id() == id)
    }
}

/// Console picker order: Today first.
pub const QUICK_DUE_OPTIONS: [RescheduleOption; 7] = [
    RescheduleOption::Today,
    RescheduleOption::Tomorrow,
    RescheduleOption::Saturday,
    RescheduleOption::Monday,
    RescheduleOption::Week(WeekOffset::Plus2Weeks),
    RescheduleOption::Week(WeekOffset::Plus4Weeks),
    RescheduleOption::Week(WeekOffset::Plus12Weeks),
];

/// Mobile order: no Today, with the day after tomorrow.
pub const RESCHEDULE_OPTIONS: [RescheduleOption; 7] = [
    RescheduleOption::Tomorrow,
    RescheduleOption::DayAfter,
    RescheduleOption::Saturday,
    RescheduleOption::Monday,
    RescheduleOption::Week(WeekOffset::Plus2Weeks),
    RescheduleOption::Week(WeekOffset::Plus4Weeks),
    RescheduleOption::Week(WeekOffset::Plus12Weeks),
];

/// `date` (`YYYY-MM-DD`) shifted by whole calendar days; an unparsable date comes back as is.
pub fn add_local_days(date: &str, days: i64) -> String {
    let Ok(parsed) = date.parse::<Date>() else {
        return date.to_string();
    };
    match parsed.checked_add(Span::new().days(days)) {
        Ok(d) => format!("{}-{:02}-{:02}", d.year(), d.month(), d.day()),
        Err(_) => date.to_string(),
    }
}

/// Days until the next `weekday` (0 = Sunday) strictly after `today`: 1..=7.
fn days_until(today: &str, weekday: i64) -> i64 {
    let current = today
        .parse::<Date>()
        .map(|d| i64::from(d.weekday().to_sunday_zero_offset()))
        .unwrap_or(0);
    (weekday - current + 6).rem_euclid(7) + 1
}

/// Date (`YYYY-MM-DD`, local) for a quick option, computed from the injected `now_ms`.
pub fn reschedule_date(option: RescheduleOption, now_ms: i64) -> String {
    let today = local_date_string(now_ms);
    let days = match option {
        RescheduleOption::Today => 0,
        RescheduleOption::Tomorrow => 1,
        RescheduleOption::DayAfter => 2,
        RescheduleOption::Saturday => days_until(&today, 6),
        RescheduleOption::Monday => days_until(&today, 1),
        RescheduleOption::Week(w) => w.days(),
    };
    add_local_days(&today, days)
}

/// New due for `date`, keeping the item's time-of-day when it has one.
pub fn with_date(due_time: Option<&str>, date: &str) -> TodoDue {
    TodoDue {
        date: date.to_string(),
        time: due_time.map(str::to_string),
    }
}

pub fn reschedule_due(due_time: Option<&str>, option: RescheduleOption, now_ms: i64) -> TodoDue {
    with_date(due_time, &reschedule_date(option, now_ms))
}

#[cfg(test)]
mod tests {
    use super::RescheduleOption as O;
    use super::*;
    use jiff::tz::TimeZone;

    fn at(s: &str) -> i64 {
        s.parse::<Date>()
            .unwrap()
            .at(12, 0, 0, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    fn ids(options: &[O]) -> Vec<&'static str> {
        options.iter().map(|o| o.id()).collect()
    }

    #[test]
    fn today_is_the_local_date_and_quick_due_lists_it_first() {
        assert_eq!(reschedule_date(O::Today, at("2026-12-31")), "2026-12-31");
        assert_eq!(
            ids(&QUICK_DUE_OPTIONS),
            [
                "today",
                "tomorrow",
                "saturday",
                "monday",
                "plus-2-weeks",
                "plus-4-weeks",
                "plus-12-weeks"
            ]
        );
    }

    #[test]
    fn tomorrow_and_day_after_across_month_and_year_ends() {
        assert_eq!(reschedule_date(O::Tomorrow, at("2026-11-12")), "2026-11-13");
        assert_eq!(reschedule_date(O::DayAfter, at("2026-11-30")), "2026-12-02");
        assert_eq!(reschedule_date(O::Tomorrow, at("2026-12-31")), "2027-01-01");
        assert_eq!(reschedule_date(O::DayAfter, at("2028-02-28")), "2028-03-01");
    }

    #[test]
    fn next_saturday_is_strictly_after_today() {
        assert_eq!(reschedule_date(O::Saturday, at("2026-11-13")), "2026-11-14");
        assert_eq!(reschedule_date(O::Saturday, at("2026-11-14")), "2026-11-21");
        assert_eq!(reschedule_date(O::Saturday, at("2026-11-15")), "2026-11-21");
    }

    #[test]
    fn next_monday_is_strictly_after_today() {
        assert_eq!(reschedule_date(O::Monday, at("2026-11-13")), "2026-11-16");
        assert_eq!(reschedule_date(O::Monday, at("2026-11-15")), "2026-11-16");
        assert_eq!(reschedule_date(O::Monday, at("2026-11-16")), "2026-11-23");
    }

    #[test]
    fn is_stable_across_a_dst_change() {
        assert_eq!(reschedule_date(O::Monday, at("2026-11-01")), "2026-11-02");
        assert_eq!(reschedule_date(O::DayAfter, at("2026-03-07")), "2026-03-09");
    }

    #[test]
    fn keeps_time_of_day_when_present_date_only_otherwise() {
        assert_eq!(
            with_date(Some("15:00"), "2026-11-20"),
            TodoDue {
                date: "2026-11-20".into(),
                time: Some("15:00".into())
            }
        );
        assert_eq!(
            reschedule_due(None, O::Tomorrow, at("2026-11-12")),
            TodoDue {
                date: "2026-11-13".into(),
                time: None
            }
        );
        assert_eq!(
            reschedule_due(Some("09:30"), O::Tomorrow, at("2026-11-12")),
            TodoDue {
                date: "2026-11-13".into(),
                time: Some("09:30".into())
            }
        );
    }

    #[test]
    fn reschedule_options_and_week_labels() {
        assert_eq!(
            ids(&RESCHEDULE_OPTIONS),
            [
                "tomorrow",
                "day-after",
                "saturday",
                "monday",
                "plus-2-weeks",
                "plus-4-weeks",
                "plus-12-weeks"
            ]
        );
        let labels: Vec<_> = RESCHEDULE_OPTIONS[4..].iter().map(|o| o.label()).collect();
        assert_eq!(labels, ["+2 weeks", "+4 weeks", "+12 weeks"]);
        assert_eq!(O::from_id("day-after"), Some(O::DayAfter));
        assert_eq!(O::from_id("nope"), None);
    }

    #[test]
    fn week_offsets_add_14_28_84_days_dst_safe() {
        let w = |w| O::Week(w);
        let p2 = w(WeekOffset::Plus2Weeks);
        let p4 = w(WeekOffset::Plus4Weeks);
        let p12 = w(WeekOffset::Plus12Weeks);
        assert_eq!(reschedule_date(p2, at("2026-11-12")), "2026-11-26");
        assert_eq!(reschedule_date(p4, at("2026-12-10")), "2027-01-07");
        assert_eq!(reschedule_date(p12, at("2026-10-20")), "2027-01-12");
        assert_eq!(reschedule_date(p4, at("2026-10-20")), "2026-11-17");
        assert_eq!(reschedule_date(p12, at("2026-02-20")), "2026-05-15");
    }
}
