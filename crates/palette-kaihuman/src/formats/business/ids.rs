//! Business ids: slugs name clients and projects, ULIDs name everything else (REF
//! formats/business/ids.ts). Only `as_slug` and `is_ulid` are reached from the capture closure;
//! `newUlid`/`ulid` (record creation) are not ported.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md).

/// Lowercase kebab-case, 2-40 characters (`^[a-z0-9][a-z0-9-]{1,39}$`).
pub type Slug = String;

/// 26 Crockford base32 characters (`^[0-7][0-9A-HJKMNP-TV-Z]{25}$`).
pub type Ulid = String;

/// `Some(s)` when `s` is a valid slug.
pub fn as_slug(s: &str) -> Option<Slug> {
    is_slug(s).then(|| s.to_string())
}

/// Whether `s` is a valid slug.
pub fn is_slug(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=40).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Whether `s` is a ULID in the canonical (uppercase) form.
pub fn is_ulid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 26
        && (b'0'..=b'7').contains(&b[0])
        && b[1..].iter().all(|c| {
            matches!(c, b'0'..=b'9' | b'A'..=b'H' | b'J' | b'K' | b'M' | b'N' | b'P'..=b'T' | b'V'..=b'Z')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_ulid_rejects_wrong_length_alphabet_and_lowercase() {
        assert!(!is_ulid("01ARYZ6S41"));
        assert!(!is_ulid("0000000000000000000000000U"));
        assert!(!is_ulid("0000000000000000000000000a"));
        assert!(!is_ulid("81ARYZ6S4100000000000000000"));
        assert!(is_ulid("01ARZ3NDEKTSV4RRFFQ69G5FAV"));
        assert!(is_ulid("00000000000000000000000000"));
    }

    #[test]
    fn as_slug_accepts_kebab_case_of_2_to_40() {
        assert_eq!(as_slug("acme-gmbh").as_deref(), Some("acme-gmbh"));
        assert_eq!(as_slug("a1").as_deref(), Some("a1"));
        let forty = "a".repeat(40);
        assert_eq!(as_slug(&forty), Some(forty));
    }

    #[test]
    fn as_slug_rejects_the_rest() {
        for bad in ["Acme", "a", "-ab", "a b", "a_b", "äb", ""] {
            assert_eq!(as_slug(bad), None, "{bad}");
        }
        assert_eq!(as_slug(&"a".repeat(41)), None);
    }
}
