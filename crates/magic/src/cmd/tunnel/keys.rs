//! What the tunnel needs to know, in one ee file `tunnel`: lines to source, all values base64
//! or hex. The same names in the environment replace the file (tests).

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use zeroize::Zeroizing;

use crate::cmd::drive::{Coded, coded};
use crate::cmd::env;

const SECRET: &str = "tunnel";
const TOKEN: &str = "MAGIC_TUNNEL_TOKEN";
const RELAY: &str = "MAGIC_TUNNEL_RELAY_CERT";
const KEY: &str = "MAGIC_TUNNEL_KEY";
const CERT: &str = "MAGIC_TUNNEL_CERT";
const ACCOUNT: &str = "MAGIC_TUNNEL_ACCOUNT";

#[derive(Default, Clone)]
pub struct Keys {
    /// Opens tunnels. The relay has only its sha256.
    pub token: Zeroizing<String>,
    /// The one certificate that the relay may show.
    pub relay_cert: Vec<u8>,
    /// The key of `*.tunnel.<domain>`. It never leaves the owner's computers.
    pub key: Zeroizing<Vec<u8>>,
    /// Its certificate and those between it and the root.
    pub chain: Vec<Vec<u8>>,
    /// The account at Let's Encrypt (JSON).
    pub account: Zeroizing<String>,
}

impl Keys {
    fn parse(get: impl Fn(&str) -> Option<String>) -> Keys {
        let bytes = |name| {
            let text = Zeroizing::new(get(name).unwrap_or_default());
            STANDARD.decode(text.as_bytes()).unwrap_or_default()
        };
        Keys {
            token: Zeroizing::new(
                get(TOKEN)
                    .filter(|t| t.len() >= 20 && t.bytes().all(|b| b.is_ascii_graphic()))
                    .unwrap_or_default(),
            ),
            relay_cert: bytes(RELAY),
            key: Zeroizing::new(bytes(KEY)),
            chain: get(CERT)
                .unwrap_or_default()
                .split(',')
                .filter_map(|c| STANDARD.decode(c).ok())
                .filter(|c| !c.is_empty())
                .collect(),
            account: Zeroizing::new(String::from_utf8(bytes(ACCOUNT)).unwrap_or_default()),
        }
    }

    fn of_text(text: &str) -> Keys {
        Keys::parse(|name| {
            text.lines()
                .find_map(|l| l.trim().strip_prefix(name)?.strip_prefix('='))
                .map(|v| v.trim().trim_matches(['"', '\'']).to_owned())
        })
    }

    fn text(&self) -> Zeroizing<String> {
        let chain: Vec<String> = self.chain.iter().map(|c| STANDARD.encode(c)).collect();
        let key = Zeroizing::new(STANDARD.encode(&*self.key));
        let account = Zeroizing::new(STANDARD.encode(self.account.as_bytes()));
        Zeroizing::new(format!(
            "{TOKEN}={}\n{RELAY}={}\n{KEY}={}\n{CERT}={}\n{ACCOUNT}={}\n",
            self.token.as_str(),
            STANDARD.encode(&self.relay_cert),
            key.as_str(),
            chain.join(","),
            account.as_str(),
        ))
    }

    /// What is there, maybe incomplete; `None` without an ee file.
    pub fn load() -> Result<Option<Keys>, Coded> {
        if !env::has_secret(SECRET) {
            return Ok(None);
        }
        let bytes = env::read_secret(SECRET).map_err(|e| coded(e.code.code(), e.msg))?;
        Ok(Some(Keys::of_text(
            std::str::from_utf8(&bytes).unwrap_or(""),
        )))
    }

    /// Everything that a tunnel needs, and whether it came from the ee file.
    pub fn complete() -> Result<(Keys, bool), Coded> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let (keys, file) = match var(TOKEN) {
            Some(_) => (Keys::parse(var), false),
            None => (Keys::load()?.unwrap_or_default(), true),
        };
        if keys.token.is_empty() || keys.relay_cert.is_empty() || keys.chain.is_empty() {
            return Err(coded(3, "no keys here: run `magic tunnel setup`"));
        }
        Ok((keys, file))
    }

    pub fn save(&self) -> Result<(), Coded> {
        env::replace_secret(SECRET, self.text().as_bytes()).map_err(|e| coded(e.code.code(), e.msg))
    }

    pub fn server_config(&self) -> Result<Arc<rustls::ServerConfig>, String> {
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(self.key.to_vec()));
        let chain = self.chain.iter().cloned().map(CertificateDer::from);
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(chain.collect(), key)
        .map_err(|e| e.to_string())?;
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }

    /// Is the certificate for this name? (`*.zone` stands in it as text.)
    pub fn covers(&self, zone: &str) -> bool {
        let name = format!("*.{zone}");
        // Context tag 2 (dNSName) and the length, so that no longer name fits.
        let mut want = vec![0x82, name.len() as u8];
        want.extend(name.as_bytes());
        self.chain
            .first()
            .is_some_and(|c| c.windows(want.len()).any(|w| w == want))
    }

    pub fn age(&self) -> Age {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        self.chain
            .first()
            .and_then(|c| lifetime(c))
            .map_or(Age::Over, |(from, to)| age(from, to, now))
    }
}

#[derive(Debug, PartialEq)]
pub enum Age {
    Fresh,
    /// Less than a third is left: get a new one, this one still works.
    Due,
    Over,
}

fn age(from: i64, to: i64, now: i64) -> Age {
    if now >= to - 3600 {
        Age::Over
    } else if to - now < (to - from) / 3 {
        Age::Due
    } else {
        Age::Fresh
    }
}

/// Tag, content and rest of the first DER element.
fn element(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, b) = b.split_first()?;
    let (&first, mut b) = b.split_first()?;
    let mut size = usize::from(first);
    if first & 0x80 != 0 {
        let (bytes, rest) = b.split_at_checked(usize::from(first & 0x7f))?;
        if bytes.len() > 3 {
            return None;
        }
        size = bytes.iter().fold(0, |n, b| n << 8 | usize::from(*b));
        b = rest;
    }
    let (content, rest) = b.split_at_checked(size)?;
    Some((tag, content, rest))
}

/// From when to when a certificate counts, in Unix seconds.
fn lifetime(cert: &[u8]) -> Option<(i64, i64)> {
    let (_, cert, _) = element(cert)?;
    let (_, mut rest, _) = element(cert)?;
    // Version (if given), serial, algorithm, issuer; then the validity.
    let skip = if rest.first()? == &0xa0 { 4 } else { 3 };
    for _ in 0..skip {
        rest = element(rest)?.2;
    }
    let (_, validity, _) = element(rest)?;
    let (a, from, rest) = element(validity)?;
    let (b, to, _) = element(rest)?;
    Some((time(a, from)?, time(b, to)?))
}

/// `YYMMDDHHMMSSZ` (tag 0x17) or `YYYYMMDDHHMMSSZ` (0x18).
fn time(tag: u8, text: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(text).ok()?.strip_suffix('Z')?;
    let (year, rest) = match tag {
        0x17 => {
            let y: i64 = text.get(..2)?.parse().ok()?;
            (if y < 50 { 2000 + y } else { 1900 + y }, text.get(2..)?)
        }
        0x18 => (text.get(..4)?.parse().ok()?, text.get(4..)?),
        _ => return None,
    };
    let n = |at: usize| rest.get(at..at + 2)?.parse::<i64>().ok();
    let (month, day) = (n(0)?, n(2)?);
    // Days since 1970 in the Gregorian calendar, with years that begin in March.
    let y = if month <= 2 { year - 1 } else { year };
    let m = (month + 9) % 12;
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1 - 719_468;
    Some(((days * 24 + n(4)?) * 60 + n(6)?) * 60 + n(8)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_keeps_everything() {
        let keys = Keys {
            token: Zeroizing::new("0123456789abcdef0123".into()),
            relay_cert: vec![1, 2, 3],
            key: Zeroizing::new(vec![4, 5]),
            chain: vec![vec![6; 40], vec![7; 50]],
            account: Zeroizing::new("{\"id\":\"x\"}".into()),
        };
        let back = Keys::of_text(&format!("# mine\n{}", keys.text().as_str()));
        assert_eq!(*back.token, *keys.token);
        assert_eq!(back.relay_cert, keys.relay_cert);
        assert_eq!(*back.key, *keys.key);
        assert_eq!(back.chain, keys.chain);
        assert_eq!(*back.account, *keys.account);
        let none = Keys::of_text("MAGIC_TUNNEL_TOKEN=short\nMAGIC_TUNNEL_CERT=%%\n");
        assert!(none.token.is_empty() && none.chain.is_empty());
    }

    #[test]
    fn the_lifetime_of_a_certificate_is_read() {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut p = rcgen::CertificateParams::new(vec!["*.tunnel.example.com".into()]).unwrap();
        p.not_before = rcgen::date_time_ymd(2027, 1, 2);
        p.not_after = rcgen::date_time_ymd(2028, 3, 1);
        let cert = p.self_signed(&key).unwrap();
        assert_eq!(
            lifetime(cert.der()),
            Some((1_798_848_000, 1_835_481_600)),
            "2027-01-02 and 2028-03-01"
        );
        let keys = Keys {
            chain: vec![cert.der().to_vec()],
            ..Keys::default()
        };
        assert!(keys.covers("tunnel.example.com"));
        assert!(!keys.covers("tunnel.example.co"));
        assert!(!keys.covers("tunnel.example.org"));
        assert_eq!(lifetime(b"no certificate"), None);
        assert_eq!(time(0x18, b"20500101000000Z"), Some(2_524_608_000));
        assert_eq!(time(0x17, b"700101000001Z"), Some(1));
    }

    #[test]
    fn a_new_certificate_is_due_in_the_last_third() {
        let day = 86_400;
        assert_eq!(age(0, 90 * day, 10 * day), Age::Fresh);
        assert_eq!(age(0, 90 * day, 61 * day), Age::Due);
        assert_eq!(age(0, 90 * day, 90 * day), Age::Over);
    }
}
