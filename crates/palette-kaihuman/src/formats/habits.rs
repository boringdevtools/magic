//! `.habit.csv`: `iso date;goal reached` rows (`x` = reached), check-in and streak statistics.
//!
//! Port of REF `formats/habits.ts`.

use std::collections::BTreeSet;

use jiff::civil::Date;

use super::dates::local_date;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HabitEntry {
    /// ISO `yyyy-mm-dd`.
    pub date: String,
    pub reached: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HabitData {
    pub entries: Vec<HabitEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HabitStats {
    pub current_streak: u32,
    pub total_count: usize,
    pub week_streak: u32,
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

pub fn parse_habit_data(csv: &str) -> HabitData {
    let text = js_trim(csv);
    let lines: Vec<&str> = text.split('\n').collect();
    let start = usize::from(lines.first().is_some_and(|l| l.contains("iso date")));
    let mut entries = Vec::new();
    for line in &lines[start..] {
        let line = js_trim(line);
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split(';');
        let (date, reached) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if !date.is_empty() && !reached.is_empty() {
            entries.push(HabitEntry {
                date: js_trim(date).to_string(),
                reached: js_trim(reached) == "x",
            });
        }
    }
    HabitData { entries }
}

/// Sorted by date, header first, no trailing newline.
pub fn serialize_habit_data(data: &HabitData) -> String {
    let mut entries = data.entries.clone();
    entries.sort_by(|a, b| a.date.cmp(&b.date));
    let mut lines = vec!["iso date;goal reached".to_string()];
    lines.extend(
        entries
            .iter()
            .map(|e| format!("{};{}", e.date, if e.reached { "x" } else { "" })),
    );
    lines.join("\n")
}

/// Marks `date` reached (a day only once).
pub fn check_in(content: &str, date: &str) -> String {
    let mut data = parse_habit_data(content);
    match data.entries.iter_mut().find(|e| e.date == date) {
        Some(e) => e.reached = true,
        None => data.entries.push(HabitEntry {
            date: date.to_string(),
            reached: true,
        }),
    }
    serialize_habit_data(&data)
}

/// Removes every row of `date`.
pub fn uncheck(content: &str, date: &str) -> String {
    let mut data = parse_habit_data(content);
    data.entries.retain(|e| e.date != date);
    serialize_habit_data(&data)
}

pub fn is_checked_in(content: &str, date: &str) -> bool {
    parse_habit_data(content)
        .entries
        .iter()
        .any(|e| e.date == date && e.reached)
}

fn parse_day(s: &str) -> Option<Date> {
    s.parse().ok()
}

/// Sunday of the week of `d`.
fn sunday(d: Date) -> Date {
    d.saturating_sub(jiff::Span::new().days(i64::from(d.weekday().to_sunday_zero_offset())))
}

/// Streaks and totals as of `today`.
pub fn calculate_stats(data: &HabitData, today: Date) -> HabitStats {
    let reached: Vec<&HabitEntry> = data.entries.iter().filter(|e| e.reached).collect();
    let total_count = reached.len();
    let mut current_streak = 0;
    let mut week_streak = 0;
    if !reached.is_empty() {
        let unique: BTreeSet<&str> = reached.iter().map(|e| e.date.as_str()).collect();
        let desc: Vec<&str> = unique.into_iter().rev().collect();
        let today_iso = local_date(today);
        let yesterday_iso = local_date(today.yesterday().unwrap_or(today));
        if desc[0] == today_iso || desc[0] == yesterday_iso {
            current_streak = 1;
            if let Some(mut current) = parse_day(desc[0]) {
                for s in &desc[1..] {
                    let Some(prev) = parse_day(s) else { break };
                    if (current - prev).get_days().abs() == 1 {
                        current_streak += 1;
                        current = prev;
                    } else {
                        break;
                    }
                }
            }
        }
        let weeks: BTreeSet<Date> = reached
            .iter()
            .filter_map(|e| parse_day(&e.date))
            .map(sunday)
            .collect();
        let week = jiff::Span::new().days(7);
        let mut check = sunday(today);
        if !weeks.contains(&check) {
            check = check.saturating_sub(week);
        }
        while weeks.contains(&check) {
            week_streak += 1;
            check = check.saturating_sub(week);
        }
    }
    HabitStats {
        current_streak,
        total_count,
        week_streak,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: Date = Date::constant(2026, 9, 23);

    fn csv() -> String {
        [
            "iso date;goal reached",
            "2026-09-19;x",
            "2026-09-21;x",
            "2026-09-22;x",
        ]
        .join("\n")
    }

    fn streak(csv: &str) -> u32 {
        calculate_stats(&parse_habit_data(csv), TODAY).current_streak
    }

    #[test]
    fn counts_the_streak_from_yesterday_until_today_is_checked_in() {
        assert_eq!(streak(&csv()), 2);
        assert_eq!(streak(&check_in(&csv(), "2026-09-23")), 3);
        assert_eq!(streak("iso date;goal reached\n2026-09-10;x"), 0);
    }

    #[test]
    fn checks_in_sorted_header_first_no_trailing_newline_a_day_only_once() {
        assert_eq!(
            check_in("iso date;goal reached\n2026-09-22;x\n", "2026-09-21"),
            "iso date;goal reached\n2026-09-21;x\n2026-09-22;x"
        );
        assert_eq!(
            check_in(&csv(), "2026-09-22").matches("2026-09-22").count(),
            1
        );
        assert!(is_checked_in(&csv(), "2026-09-22"));
        assert!(!is_checked_in(&csv(), "2026-09-23"));
    }

    #[test]
    fn unchecks_and_counts_weeks() {
        assert_eq!(
            uncheck(&csv(), "2026-09-21"),
            "iso date;goal reached\n2026-09-19;x\n2026-09-22;x"
        );
        let stats = calculate_stats(&parse_habit_data(&csv()), TODAY);
        // Sunday 09-20 holds 21 and 22, the week before holds the 19th (Saturday).
        assert_eq!((stats.total_count, stats.week_streak), (3, 2));
        assert_eq!(
            calculate_stats(&HabitData::default(), TODAY),
            HabitStats {
                current_streak: 0,
                total_count: 0,
                week_streak: 0
            }
        );
    }
}
