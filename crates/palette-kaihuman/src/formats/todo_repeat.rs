//! Recurrence rules for todos: the `::repeat::` value on a todo's metadata line.
//!
//! Port of REF `formats/todo-repeat.ts`, only what the palette calls (`parseRepeat` and
//! `formatRepeat`, reached through the `.todos.md` parser and serializer). Grammar (`<on>` is
//! optional and depends on the unit):
//!
//! ```text
//! daily | weekdays | weekly | monthly | yearly | every <N> day(s)|week(s)|month(s)|year(s)
//! followed by `:<on>`:
//!   weeks  -> weekday list, e.g. `weekly:mon,thu`, `every 2 weeks:fri`
//!   months -> day of month 1-31 or `last`, e.g. `monthly:15`, `monthly:last`
//!   years  -> MM-DD, e.g. `yearly:02-29`
//! ```

/// 0 = Monday ... 6 = Sunday.
pub type Weekday = u8;

/// Day of the month a monthly rule lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonthDay {
    Day(u32),
    Last,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TodoRepeat {
    Day {
        interval: u32,
    },
    Week {
        interval: u32,
        weekdays: Option<Vec<Weekday>>,
    },
    Month {
        interval: u32,
        day: Option<MonthDay>,
    },
    /// `date` is `MM-DD`.
    Year {
        interval: u32,
        date: Option<String>,
    },
}

pub const WEEKDAY_NAMES: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const WORKDAYS: [Weekday; 5] = [0, 1, 2, 3, 4];
pub const MAX_REPEAT_INTERVAL: u32 = 999;

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Day,
    Week,
    Month,
    Year,
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_on(unit: Unit, on: &str) -> Option<TodoRepeat> {
    // Interval is filled in by the caller.
    match unit {
        Unit::Week => {
            let mut days = Vec::new();
            for part in on.split(',') {
                let index = WEEKDAY_NAMES.iter().position(|n| *n == part.trim())?;
                days.push(index as Weekday);
            }
            days.sort_unstable();
            days.dedup();
            Some(TodoRepeat::Week {
                interval: 0,
                weekdays: Some(days),
            })
        }
        Unit::Month => {
            if on == "last" {
                return Some(TodoRepeat::Month {
                    interval: 0,
                    day: Some(MonthDay::Last),
                });
            }
            if !(ascii_digits(on) && on.len() <= 2) {
                return None;
            }
            let day: u32 = on.parse().ok()?;
            if !(1..=31).contains(&day) {
                return None;
            }
            Some(TodoRepeat::Month {
                interval: 0,
                day: Some(MonthDay::Day(day)),
            })
        }
        Unit::Year => {
            let (mm, dd) = on.split_once('-')?;
            if mm.len() != 2 || dd.len() != 2 || !ascii_digits(mm) || !ascii_digits(dd) {
                return None;
            }
            let (m, d): (u32, u32) = (mm.parse().ok()?, dd.parse().ok()?);
            if !(1..=12).contains(&m) || d < 1 || d > days_in_month(2000, m) {
                return None;
            }
            Some(TodoRepeat::Year {
                interval: 0,
                date: Some(on.to_string()),
            })
        }
        Unit::Day => None,
    }
}

fn with_interval(repeat: TodoRepeat, n: u32) -> TodoRepeat {
    match repeat {
        TodoRepeat::Day { .. } => TodoRepeat::Day { interval: n },
        TodoRepeat::Week { weekdays, .. } => TodoRepeat::Week {
            interval: n,
            weekdays,
        },
        TodoRepeat::Month { day, .. } => TodoRepeat::Month { interval: n, day },
        TodoRepeat::Year { date, .. } => TodoRepeat::Year { interval: n, date },
    }
}

fn bare(unit: Unit) -> TodoRepeat {
    match unit {
        Unit::Day => TodoRepeat::Day { interval: 0 },
        Unit::Week => TodoRepeat::Week {
            interval: 0,
            weekdays: None,
        },
        Unit::Month => TodoRepeat::Month {
            interval: 0,
            day: None,
        },
        Unit::Year => TodoRepeat::Year {
            interval: 0,
            date: None,
        },
    }
}

/// Splits `rest` into the optional `:<on>` part; `None` when something else follows.
fn split_on(rest: &str) -> Option<Option<&str>> {
    if rest.is_empty() {
        return Some(None);
    }
    let on = rest.strip_prefix(':')?;
    if on.is_empty() || on.chars().any(char::is_whitespace) {
        return None;
    }
    Some(Some(on))
}

/// Parse a `::repeat::` value; unknown or malformed rules are `None`.
pub fn parse_repeat(value: &str) -> Option<TodoRepeat> {
    let v = value
        .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        .to_lowercase();
    let named: [(&str, Unit); 5] = [
        ("daily", Unit::Day),
        ("weekdays", Unit::Week),
        ("weekly", Unit::Week),
        ("monthly", Unit::Month),
        ("yearly", Unit::Year),
    ];
    for (name, unit) in named {
        let Some(rest) = v.strip_prefix(name) else {
            continue;
        };
        let on = split_on(rest)?;
        let repeat = match on {
            Some(_) if name == "weekdays" => return None,
            Some(on) => parse_on(unit, on)?,
            None if name == "weekdays" => TodoRepeat::Week {
                interval: 0,
                weekdays: Some(WORKDAYS.to_vec()),
            },
            None => bare(unit),
        };
        return Some(with_interval(repeat, 1));
    }
    // every <N> day(s)|week(s)|month(s)|year(s)
    let rest = v.strip_prefix("every")?;
    let after_ws = rest.trim_start();
    if after_ws.len() == rest.len() {
        return None;
    }
    let digits_end = after_ws
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(after_ws.len());
    let (digits, rest) = after_ws.split_at(digits_end);
    if digits.is_empty() {
        return None;
    }
    let after_ws = rest.trim_start();
    if after_ws.len() == rest.len() {
        return None;
    }
    let (unit, rest) = [
        ("day", Unit::Day),
        ("week", Unit::Week),
        ("month", Unit::Month),
        ("year", Unit::Year),
    ]
    .into_iter()
    .find_map(|(name, unit)| after_ws.strip_prefix(name).map(|rest| (unit, rest)))?;
    let rest = rest.strip_prefix('s').unwrap_or(rest);
    let on = split_on(rest)?;
    let interval: u32 = digits.parse().ok()?;
    if !(1..=MAX_REPEAT_INTERVAL).contains(&interval) {
        return None;
    }
    let repeat = match on {
        Some(on) => parse_on(unit, on)?,
        None => bare(unit),
    };
    Some(with_interval(repeat, interval))
}

/// Canonical `::repeat::` value; `parse_repeat(format_repeat(r))` gives `r` back.
pub fn format_repeat(r: &TodoRepeat) -> String {
    let (unit, interval) = match r {
        TodoRepeat::Day { interval } => ("day", *interval),
        TodoRepeat::Week { interval, .. } => ("week", *interval),
        TodoRepeat::Month { interval, .. } => ("month", *interval),
        TodoRepeat::Year { interval, .. } => ("year", *interval),
    };
    if let TodoRepeat::Week {
        interval: 1,
        weekdays: Some(days),
    } = r
        && days.as_slice() == WORKDAYS
    {
        return "weekdays".to_string();
    }
    let base = if interval == 1 {
        match unit {
            "day" => "daily".to_string(),
            "week" => "weekly".to_string(),
            "month" => "monthly".to_string(),
            _ => "yearly".to_string(),
        }
    } else {
        format!("every {interval} {unit}s")
    };
    let on = match r {
        TodoRepeat::Week {
            weekdays: Some(days),
            ..
        } if !days.is_empty() => Some(
            days.iter()
                .map(|d| WEEKDAY_NAMES.get(usize::from(*d)).copied().unwrap_or(""))
                .collect::<Vec<_>>()
                .join(","),
        ),
        TodoRepeat::Month {
            day: Some(MonthDay::Day(d)),
            ..
        } => Some(d.to_string()),
        TodoRepeat::Month {
            day: Some(MonthDay::Last),
            ..
        } => Some("last".to_string()),
        TodoRepeat::Year {
            date: Some(date), ..
        } if !date.is_empty() => Some(date.clone()),
        _ => None,
    };
    match on {
        Some(on) => format!("{base}:{on}"),
        None => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn week(interval: u32, days: Option<&[u8]>) -> TodoRepeat {
        TodoRepeat::Week {
            interval,
            weekdays: days.map(<[u8]>::to_vec),
        }
    }

    #[test]
    fn round_trips_every_rule() {
        let table: Vec<(&str, TodoRepeat)> = vec![
            ("daily", TodoRepeat::Day { interval: 1 }),
            ("weekdays", week(1, Some(&[0, 1, 2, 3, 4]))),
            ("weekly", week(1, None)),
            ("weekly:mon,thu", week(1, Some(&[0, 3]))),
            (
                "monthly",
                TodoRepeat::Month {
                    interval: 1,
                    day: None,
                },
            ),
            (
                "monthly:15",
                TodoRepeat::Month {
                    interval: 1,
                    day: Some(MonthDay::Day(15)),
                },
            ),
            (
                "monthly:last",
                TodoRepeat::Month {
                    interval: 1,
                    day: Some(MonthDay::Last),
                },
            ),
            (
                "yearly",
                TodoRepeat::Year {
                    interval: 1,
                    date: None,
                },
            ),
            (
                "yearly:02-29",
                TodoRepeat::Year {
                    interval: 1,
                    date: Some("02-29".into()),
                },
            ),
            ("every 3 days", TodoRepeat::Day { interval: 3 }),
            ("every 2 weeks:fri", week(2, Some(&[4]))),
            (
                "every 6 months:31",
                TodoRepeat::Month {
                    interval: 6,
                    day: Some(MonthDay::Day(31)),
                },
            ),
            (
                "every 2 years",
                TodoRepeat::Year {
                    interval: 2,
                    date: None,
                },
            ),
        ];
        for (text, rule) in table {
            assert_eq!(parse_repeat(text), Some(rule.clone()), "{text}");
            assert_eq!(format_repeat(&rule), text);
        }
    }

    #[test]
    fn normalises_equivalent_spellings() {
        let fmt = |s: &str| format_repeat(&parse_repeat(s).unwrap());
        assert_eq!(fmt("Every 1 Day"), "daily");
        assert_eq!(fmt("every 1 weeks:fri,mon,fri"), "weekly:mon,fri");
        assert_eq!(fmt("weekly:mon,tue,wed,thu,fri"), "weekdays");
    }

    #[test]
    fn rejects_malformed_rules() {
        for text in [
            "",
            "hourly",
            "every day",
            "every 0 days",
            "every 1000 days",
            "weekly:funday",
            "monthly:32",
            "monthly:0",
            "yearly:02-30",
            "yearly:13-01",
            "daily:mon",
            "weekdays:mon",
        ] {
            assert_eq!(parse_repeat(text), None, "{text:?}");
        }
    }
}
