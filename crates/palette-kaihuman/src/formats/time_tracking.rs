//! `.timetracking.csv`: `iso date;time` rows, newest day first, `HH:MM` start/end pairs.
//!
//! Port of REF `formats/time-tracking.ts` (parse, serialize, durations, start/stop, pause).

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interval {
    /// `HH:MM`.
    pub start: String,
    /// `HH:MM`; `None` while running.
    pub end: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayEntry {
    /// `YYYY-MM-DD`.
    pub date: String,
    pub intervals: Vec<Interval>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimeTrackingData {
    pub entries: Vec<DayEntry>,
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// `iso date;time` then `2019-12-02;07:54,12:59,13:29,18:34`.
pub fn parse_time_tracking(csv: &str) -> TimeTrackingData {
    if csv.is_empty() {
        return TimeTrackingData::default();
    }
    let text = js_trim(csv);
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let start = usize::from(
        lines
            .first()
            .is_some_and(|l| l.to_lowercase().starts_with("iso")),
    );
    let mut entries = Vec::new();
    for line in &lines[start..] {
        let line = js_trim(line);
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split(';');
        let (date, times) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if date.is_empty() || times.is_empty() {
            continue;
        }
        let times: Vec<&str> = times
            .split(',')
            .filter(|t| !js_trim(t).is_empty())
            .collect();
        let intervals = times
            .chunks(2)
            .map(|c| Interval {
                start: c[0].to_string(),
                end: c.get(1).map(|e| e.to_string()),
            })
            .collect();
        entries.push(DayEntry {
            date: date.to_string(),
            intervals,
        });
    }
    entries.sort_by(|a, b| b.date.cmp(&a.date));
    TimeTrackingData { entries }
}

pub fn serialize_time_tracking(data: &TimeTrackingData) -> String {
    let mut sorted = data.entries.clone();
    sorted.sort_by(|a, b| b.date.cmp(&a.date));
    let mut csv = String::from("iso date;time\n");
    for e in &sorted {
        let mut times = Vec::new();
        for i in &e.intervals {
            times.push(i.start.as_str());
            if let Some(end) = i.end.as_deref().filter(|s| !s.is_empty()) {
                times.push(end);
            }
        }
        csv.push_str(&format!("{};{}\n", e.date, times.join(",")));
    }
    csv
}

/// `HH:MM` as minutes (`Number()` of each part, NaN as 0); `None` below two parts.
fn minutes(hm: &str) -> Option<i64> {
    let nums: Vec<i64> = hm
        .split(':')
        .map(|p| p.trim().parse::<i64>().unwrap_or(0))
        .collect();
    (nums.len() >= 2).then(|| nums[0] * 60 + nums[1])
}

/// `HH:MM` of minutes since midnight.
pub fn hm(minutes: i64) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Worked minutes of a day; an interval still running counts to `now_hm` on `today` only.
pub fn calculate_duration_minutes(entry: &DayEntry, today: &str, now_hm: &str) -> i64 {
    let mut total = 0;
    for i in &entry.intervals {
        let Some(start) = minutes(&i.start) else {
            continue;
        };
        let end = match i.end.as_deref().filter(|e| !e.is_empty()) {
            Some(e) => minutes(e),
            None if entry.date == today => minutes(now_hm),
            None => continue,
        };
        if let Some(end) = end.filter(|e| *e >= start) {
            total += end - start;
        }
    }
    total
}

/// `3h 05m`-style label as the TS shows it: `{h}h {m}m`.
pub fn format_duration(minutes: i64) -> String {
    format!("{}h {}m", minutes / 60, minutes % 60)
}

/// Stops a running interval of `today`, else starts one (a new day goes first).
pub fn toggle_start_stop(data: &TimeTrackingData, today: &str, now_hm: &str) -> TimeTrackingData {
    let mut out = data.clone();
    match out.entries.iter_mut().find(|e| e.date == today) {
        None => out.entries.insert(
            0,
            DayEntry {
                date: today.to_string(),
                intervals: vec![Interval {
                    start: now_hm.to_string(),
                    end: None,
                }],
            },
        ),
        Some(entry) => match entry.intervals.last_mut() {
            Some(last) if last.end.as_deref().is_none_or(str::is_empty) => {
                last.end = Some(now_hm.to_string());
            }
            _ => entry.intervals.push(Interval {
                start: now_hm.to_string(),
                end: None,
            }),
        },
    }
    out
}

/// Cuts `pause_minutes` out of the middle of the latest finished interval of `today` that is
/// longer than the pause. `None` when nothing fits.
pub fn add_pause(
    data: &TimeTrackingData,
    today: &str,
    pause_minutes: i64,
) -> Option<TimeTrackingData> {
    let mut out = data.clone();
    let entry = out.entries.iter_mut().find(|e| e.date == today)?;
    for i in (0..entry.intervals.len()).rev() {
        let interval = &entry.intervals[i];
        let Some(end) = interval.end.as_deref().filter(|e| !e.is_empty()) else {
            continue;
        };
        let start_min = minutes(&interval.start).unwrap_or(0);
        let end_min = minutes(end).unwrap_or(0);
        let dur = end_min - start_min;
        if dur > pause_minutes {
            let half = (dur - pause_minutes) / 2;
            let split1_end = start_min + half;
            let split2_start = split1_end + pause_minutes;
            let first = Interval {
                start: interval.start.clone(),
                end: Some(hm(split1_end)),
            };
            let second = Interval {
                start: hm(split2_start),
                end: interval.end.clone(),
            };
            entry.intervals.splice(i..=i, [first, second]);
            return Some(out);
        }
    }
    None
}

pub fn is_running(data: &TimeTrackingData, today: &str) -> bool {
    data.entries
        .iter()
        .find(|e| e.date == today)
        .and_then(|e| e.intervals.last())
        .is_some_and(|l| l.end.as_deref().is_none_or(str::is_empty))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: &str = "2026-09-23";

    fn toggle(csv: &str) -> String {
        serialize_time_tracking(&toggle_start_stop(
            &parse_time_tracking(csv),
            TODAY,
            "10:30",
        ))
    }

    #[test]
    fn stops_a_running_timer_and_starts_a_new_day_newest_first() {
        assert_eq!(
            toggle("iso date;time\n2026-09-23;08:00,12:00,12:30\n2026-09-22;08:00,17:00\n"),
            "iso date;time\n2026-09-23;08:00,12:00,12:30,10:30\n2026-09-22;08:00,17:00\n"
        );
        assert_eq!(
            toggle("iso date;time\n2026-09-22;08:00,17:00\n"),
            "iso date;time\n2026-09-23;10:30\n2026-09-22;08:00,17:00\n"
        );
    }

    #[test]
    fn round_trips_sorted_files() {
        let csv = "iso date;time\n2026-09-23;08:00,12:00,12:30\n2026-09-22;08:00,17:00\n";
        assert_eq!(serialize_time_tracking(&parse_time_tracking(csv)), csv);
        assert_eq!(
            serialize_time_tracking(&parse_time_tracking("")),
            "iso date;time\n"
        );
    }

    #[test]
    fn sums_durations_and_counts_a_running_one_only_today() {
        let data = parse_time_tracking(
            "iso date;time\n2026-09-23;08:00,12:00,12:30\n2026-09-22;08:00,17:00,18:00\n",
        );
        assert_eq!(
            calculate_duration_minutes(&data.entries[0], TODAY, "13:00"),
            270
        );
        assert_eq!(
            calculate_duration_minutes(&data.entries[1], TODAY, "13:00"),
            540
        );
        assert_eq!(format_duration(270), "4h 30m");
        assert!(is_running(&data, TODAY));
        assert!(!is_running(&data, "2026-09-21"));
    }

    #[test]
    fn pause_splits_the_latest_long_enough_interval() {
        let data = parse_time_tracking("iso date;time\n2026-09-23;08:00,17:00\n");
        let out = add_pause(&data, TODAY, 60).unwrap();
        assert_eq!(
            serialize_time_tracking(&out),
            "iso date;time\n2026-09-23;08:00,12:00,13:00,17:00\n"
        );
        assert!(add_pause(&data, TODAY, 540).is_none());
        assert!(add_pause(&data, "2026-01-01", 5).is_none());
    }
}
