//! Local calendar day as `YYYY-MM-DD`. REF `formats/dates.ts` (`localDate`).

use jiff::civil::Date;

/// `2026-09-24`: the local calendar day. The year is not padded, as `getFullYear()` is not.
pub fn local_date(date: Date) -> String {
    format!("{}-{:02}-{:02}", date.year(), date.month(), date.day())
}

/// Today's local calendar day.
pub fn today() -> String {
    local_date(jiff::Zoned::now().date())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pads_month_and_day() {
        assert_eq!(local_date(Date::constant(2026, 9, 24)), "2026-09-24");
        assert_eq!(local_date(Date::constant(2026, 1, 5)), "2026-01-05");
        assert_eq!(local_date(Date::constant(2026, 12, 31)), "2026-12-31");
    }

    #[test]
    fn today_is_iso_shaped() {
        let day = today();
        assert_eq!(day.len(), 10);
        assert_eq!(day.matches('-').count(), 2);
    }
}
