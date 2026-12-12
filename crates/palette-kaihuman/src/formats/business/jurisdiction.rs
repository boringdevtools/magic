//! Jurisdiction rules (REF formats/business/jurisdiction.ts). Only the retention period is in the
//! capture closure (`repo.ts` checks `retain_until`). Not ported (issue.ts only): `checkIssue`,
//! `legalNotes`, `exemptionReasons`, the note constants.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md).

/// Years an issued document must be kept: 8 for `de`, 10 for `generic` (and anything else).
pub fn retention_years(code: &str) -> i32 {
    if code == "de" { 8 } else { 10 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn de_keeps_8_years_and_generic_10() {
        assert_eq!(retention_years("de"), 8);
        assert_eq!(retention_years("generic"), 10);
    }
}
