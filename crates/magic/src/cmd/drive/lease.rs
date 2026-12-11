//! Pure lease decisions (D4): files `<host>.<epoch>` in the remote lease dir.
#![allow(dead_code)]

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lease {
    Take,
    Skip(String),
    Keep,
    Release,
}

pub fn file_name(host: &str, now: u64) -> String {
    format!("{host}.{now}")
}

/// `rclone lsf` stdout: one name per line; dirs (trailing `/`) and names without `<host>.<digits>` ignored.
pub fn parse_names(lsf_stdout: &str) -> Vec<(String, u64)> {
    lsf_stdout
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() || l.ends_with('/') {
                return None;
            }
            let (host, epoch) = l.rsplit_once('.')?;
            if host.is_empty() || epoch.is_empty() || !epoch.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some((host.to_string(), epoch.parse().ok()?))
        })
        .collect()
}

fn fresh(epoch: u64, now: u64, ttl: u64) -> bool {
    now.saturating_sub(epoch) < ttl
}

/// Before touch: another fresh host = `Skip`, else `Take`. After touch: with another fresh host
/// present the smaller host name `Keep`s, the other `Release`s; none = `Keep`.
pub fn decide(
    mine: &str,
    entries: &[(String, u64)],
    now: u64,
    ttl: u64,
    after_touch: bool,
) -> Lease {
    let other = entries
        .iter()
        .filter(|(h, e)| h != mine && fresh(*e, now, ttl))
        .map(|(h, _)| h.as_str())
        .min();
    match (after_touch, other) {
        (false, Some(h)) => Lease::Skip(h.to_string()),
        (false, None) => Lease::Take,
        (true, Some(h)) if h < mine => Lease::Release,
        (true, _) => Lease::Keep,
    }
}

/// File names of own leases older than `ttl` (to delete).
pub fn stale_own(mine: &str, entries: &[(String, u64)], now: u64, ttl: u64) -> Vec<String> {
    entries
        .iter()
        .filter(|(h, e)| h == mine && !fresh(*e, now, ttl))
        .map(|(h, e)| file_name(h, *e))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(h: &str, t: u64) -> (String, u64) {
        (h.to_string(), t)
    }

    #[test]
    fn parse_ignores_junk() {
        let out = "lap.100\nsub/\njunk\n.5\nhost.name.200\nx.12a\n\nbad.\n  pc.7  \n";
        assert_eq!(
            parse_names(out),
            vec![e("lap", 100), e("host.name", 200), e("pc", 7)]
        );
        assert!(parse_names("").is_empty());
    }

    #[test]
    fn file_name_format() {
        assert_eq!(file_name("lap", 42), "lap.42");
    }

    #[test]
    fn decide_before_touch() {
        let (now, ttl) = (1000, 600);
        assert_eq!(decide("a", &[], now, ttl, false), Lease::Take);
        assert_eq!(decide("a", &[e("a", 990)], now, ttl, false), Lease::Take);
        assert_eq!(
            decide("a", &[e("b", 500)], now, ttl, false),
            Lease::Skip("b".into())
        );
        assert_eq!(decide("a", &[e("b", 400)], now, ttl, false), Lease::Take);
        assert_eq!(
            decide("a", &[e("b", 401)], now, ttl, false),
            Lease::Skip("b".into())
        );
        // future epoch (skew) counts as fresh
        assert_eq!(
            decide("a", &[e("b", 2000)], now, ttl, false),
            Lease::Skip("b".into())
        );
    }

    #[test]
    fn decide_after_touch() {
        let (now, ttl) = (1000, 600);
        let both = [e("a", 1000), e("b", 999)];
        assert_eq!(decide("a", &both, now, ttl, true), Lease::Keep);
        assert_eq!(decide("b", &both, now, ttl, true), Lease::Release);
        assert_eq!(decide("a", &[e("a", 1000)], now, ttl, true), Lease::Keep);
        assert_eq!(
            decide("b", &[e("a", 100), e("b", 1000)], now, ttl, true),
            Lease::Keep
        );
    }

    #[test]
    fn stale_own_lists_old_own_only() {
        let en = [e("a", 100), e("a", 900), e("b", 100)];
        assert_eq!(stale_own("a", &en, 1000, 600), vec!["a.100".to_string()]);
        assert!(stale_own("c", &en, 1000, 600).is_empty());
    }
}
