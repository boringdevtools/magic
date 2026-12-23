//! Peer check (D9) and wrong-key backoff (D10); pure.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

const FREE: u32 = 4;
const CAP: Duration = Duration::from_secs(300);
const FORGET: Duration = Duration::from_secs(60 * 60);
const MAX_ENTRIES: usize = 1024;

/// Only local networks and Tailscale may talk to the server.
pub fn peer_ok(ip: IpAddr) -> bool {
    match norm(ip) {
        IpAddr::V4(a) => {
            let [x, y, ..] = a.octets();
            // the last one is 100.64/10 (Tailscale)
            a.is_loopback() || a.is_private() || a.is_link_local() || (x == 100 && y & 0xc0 == 64)
        }
        IpAddr::V6(a) => {
            let first = a.segments()[0];
            // fe80::/10 and fc00::/7
            a.is_loopback() || first & 0xffc0 == 0xfe80 || first & 0xfe00 == 0xfc00
        }
    }
}

/// An IPv4-mapped IPv6 address as IPv4.
pub fn norm(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(a) => a.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

struct Entry {
    fails: u32,
    last: Instant,
    until: Instant,
}

/// Wrong keys per peer address.
#[derive(Default)]
pub struct Throttle {
    table: HashMap<IpAddr, Entry>,
}

impl Throttle {
    /// Time left before `ip` may try again.
    pub fn blocked(&self, ip: IpAddr, now: Instant) -> Option<Duration> {
        let until = self.table.get(&norm(ip))?.until;
        until.checked_duration_since(now).filter(|d| !d.is_zero())
    }

    /// Records a wrong key; returns the new wait, if any.
    pub fn fail(&mut self, ip: IpAddr, now: Instant) -> Option<Duration> {
        let ip = norm(ip);
        if !self.table.contains_key(&ip) && self.table.len() >= MAX_ENTRIES {
            let oldest = self.table.iter().min_by_key(|(_, e)| e.last);
            if let Some(oldest) = oldest.map(|(ip, _)| *ip) {
                self.table.remove(&oldest);
            }
        }
        let entry = self.table.entry(ip).or_insert(Entry {
            fails: 0,
            last: now,
            until: now,
        });
        if now.saturating_duration_since(entry.last) >= FORGET {
            entry.fails = 0;
        }
        entry.fails = entry.fails.saturating_add(1);
        entry.last = now;
        // 1 s at the first blocked failure, then doubles; 2^9 s is over the cap.
        let wait = entry
            .fails
            .checked_sub(FREE + 1)
            .map(|n| Duration::from_secs(1 << n.min(9)).min(CAP));
        entry.until = wait.map_or(now, |w| now + w);
        wait
    }

    /// A right key forgets the failures.
    pub fn ok(&mut self, ip: IpAddr) {
        self.table.remove(&norm(ip));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn peer_ranges() {
        let yes = [
            "127.0.0.1",
            "127.255.255.255",
            "10.0.0.0",
            "10.255.255.255",
            "172.16.0.0",
            "172.31.255.255",
            "192.168.0.0",
            "192.168.255.255",
            "169.254.0.0",
            "169.254.255.255",
            "100.64.0.0",
            "100.127.255.255",
            "::1",
            "fe80::",
            "febf:ffff::1",
            "fc00::",
            "fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.2",
            "::ffff:100.100.0.1",
        ];
        let no = [
            "0.0.0.0",
            "9.255.255.255",
            "11.0.0.0",
            "126.255.255.255",
            "128.0.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.167.255.255",
            "192.169.0.0",
            "169.253.255.255",
            "169.255.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "8.8.8.8",
            "255.255.255.255",
            "224.0.0.1",
            "::",
            "::2",
            "fbff:ffff::1",
            "fe00::1",
            "fe7f:ffff::1",
            "fec0::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:8.8.8.8",
            "::127.0.0.1",
            "::192.168.1.2",
        ];
        for a in yes {
            assert!(peer_ok(ip(a)), "{a}");
        }
        for a in no {
            assert!(!peer_ok(ip(a)), "{a}");
        }
    }

    #[test]
    fn norm_unmaps_only_mapped_addresses() {
        assert_eq!(norm(ip("::ffff:10.0.0.1")), ip("10.0.0.1"));
        assert_eq!(norm(ip("10.0.0.1")), ip("10.0.0.1"));
        assert_eq!(norm(ip("::1")), ip("::1"));
    }

    #[test]
    fn ladder_and_cap() {
        let mut t = Throttle::default();
        let (a, now) = (ip("10.0.0.1"), Instant::now());
        for _ in 0..4 {
            assert_eq!(t.fail(a, now), None);
            assert_eq!(t.blocked(a, now), None);
        }
        for want in [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300] {
            assert_eq!(t.fail(a, now), Some(Duration::from_secs(want)));
        }
        for _ in 0..100 {
            assert_eq!(t.fail(a, now), Some(CAP));
        }
        assert_eq!(t.blocked(a, now), Some(CAP));
    }

    #[test]
    fn block_runs_out() {
        let mut t = Throttle::default();
        let (a, now) = (ip("10.0.0.1"), Instant::now());
        for _ in 0..6 {
            t.fail(a, now);
        }
        let later = now + Duration::from_millis(500);
        assert_eq!(t.blocked(a, later), Some(Duration::from_millis(1500)));
        assert_eq!(t.blocked(a, now + Duration::from_secs(2)), None);
        assert_eq!(t.blocked(ip("10.0.0.2"), now), None);
    }

    #[test]
    fn right_key_resets_and_mapped_is_the_same_peer() {
        let mut t = Throttle::default();
        let (v4, mapped, now) = (ip("10.0.0.1"), ip("::ffff:10.0.0.1"), Instant::now());
        for _ in 0..3 {
            t.fail(v4, now);
        }
        for _ in 0..2 {
            t.fail(mapped, now);
        }
        assert!(t.blocked(v4, now).is_some());
        assert!(t.blocked(mapped, now).is_some());
        t.ok(mapped);
        assert_eq!(t.blocked(v4, now), None);
        assert_eq!(t.fail(v4, now), None);
    }

    #[test]
    fn one_hour_without_failure_starts_again() {
        let mut t = Throttle::default();
        let (a, now) = (ip("10.0.0.1"), Instant::now());
        for _ in 0..5 {
            t.fail(a, now);
        }
        let almost = now + FORGET - Duration::from_secs(1);
        assert_eq!(t.fail(a, almost), Some(Duration::from_secs(2)));
        assert_eq!(t.fail(a, almost + FORGET), None);
    }

    #[test]
    fn table_drops_the_oldest_failure() {
        let mut t = Throttle::default();
        let now = Instant::now();
        let at = |i: u32| now + Duration::from_millis(u64::from(i));
        let peer = |i: u32| IpAddr::from((0x0a00_0000 + i).to_be_bytes());
        for i in 0..1024 {
            t.fail(peer(i), at(i));
        }
        // peer 0 fails again, so peer 1 is now the oldest
        t.fail(peer(0), at(2000));
        assert_eq!(t.table.len(), 1024);
        t.fail(peer(5000), at(2001));
        assert_eq!(t.table.len(), 1024);
        assert!(t.table.contains_key(&peer(0)));
        assert!(!t.table.contains_key(&peer(1)));
        assert!(t.table.contains_key(&peer(5000)));
    }
}
