//! Local calendar day as `YYYY-MM-DD`. REF `formats/dates.ts` (`localDate`).

use jiff::civil::Date;

/// `2026-09-24`: the local calendar day. The year is not padded, as `getFullYear()` is not.
pub fn local_date(date: Date) -> String {
    format!("{}-{:02}-{:02}", date.year(), date.month(), date.day())
}

static ZONE: std::sync::RwLock<Option<jiff::tz::TimeZone>> = std::sync::RwLock::new(None);

/// Pins the "local" zone of every todo/log date function (`kh` sets it from `KH_NOW`, so a
/// fixed clock keeps its own zone); `None` = the system zone again.
pub fn set_zone(tz: Option<jiff::tz::TimeZone>) {
    if let Ok(mut z) = ZONE.write() {
        *z = tz;
    }
}

/// The zone "local" dates are computed in: the pinned one, else the system zone.
pub fn zone() -> jiff::tz::TimeZone {
    ZONE.read()
        .ok()
        .and_then(|z| z.clone())
        .unwrap_or_else(jiff::tz::TimeZone::system)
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
