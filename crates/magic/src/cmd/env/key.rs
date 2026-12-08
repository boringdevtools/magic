//! Master key (MK): 32 random bytes with the text form `EEK1…`.
#![allow(dead_code)]

use std::fmt;
use std::io;

use age::secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const PREFIX: &str = "EEK1";
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const BODY_LEN: usize = 56;

/// Why a key text did not parse. Never carries the text itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KeyError {
    Prefix,
    Length,
    Alphabet,
    Checksum,
}

impl fmt::Debug for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            KeyError::Prefix => "not an ee key (prefix)",
            KeyError::Length => "not an ee key (length)",
            KeyError::Alphabet => "not an ee key (characters)",
            KeyError::Checksum => "not an ee key (checksum)",
        })
    }
}

impl std::error::Error for KeyError {}

/// No `Debug`: a key must never reach a log line.
pub struct MasterKey(Zeroizing<[u8; 32]>);

impl MasterKey {
    pub fn generate() -> io::Result<Self> {
        let mut b = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut b[..]).map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Self(b))
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn to_text(&self) -> SecretString {
        let mut raw = Zeroizing::new([0u8; 35]);
        raw[..32].copy_from_slice(&self.0[..]);
        let sum = Sha256::digest(&self.0[..]);
        raw[32..].copy_from_slice(&sum[..3]);
        let mut s = String::with_capacity(PREFIX.len() + BODY_LEN);
        s.push_str(PREFIX);
        s.push_str(&base32(&raw[..]));
        SecretString::from(s)
    }

    pub fn parse(text: &str) -> Result<Self, KeyError> {
        let t = text.trim();
        let body = t.strip_prefix(PREFIX).ok_or(KeyError::Prefix)?;
        if body.len() != BODY_LEN {
            return Err(KeyError::Length);
        }
        let raw = unbase32(body).ok_or(KeyError::Alphabet)?;
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&raw[..32]);
        let sum = Sha256::digest(&key[..]);
        if sum[..3] != raw[32..] {
            return Err(KeyError::Checksum);
        }
        Ok(Self(key))
    }

    /// First 8 hex digits of `sha256("magic-ee-keyid-v1\0" ‖ text)`.
    pub fn id(&self) -> String {
        let text = self.to_text();
        let mut h = Sha256::new();
        h.update(b"magic-ee-keyid-v1\0");
        h.update(text.expose_secret().as_bytes());
        h.finalize()[..4]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Constant-time comparison.
    pub fn ct_eq(&self, other: &Self) -> bool {
        let mut d = 0u8;
        for (a, b) in self.0.iter().zip(other.0.iter()) {
            d |= a ^ b;
        }
        d == 0
    }
}

/// RFC 4648 base32, upper case, no padding.
fn base32(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(5) * 8);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &b in data {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((acc >> bits) & 31) as usize] as char);
        }
        acc &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(ALPHABET[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn unbase32(s: &str) -> Option<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(Vec::with_capacity(s.len() * 5 / 8));
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = ALPHABET.iter().position(|&a| a == c)? as u32;
        acc = (acc << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// One key per line; blank lines are ignored.
pub fn parse_list(text: &str) -> Result<Vec<MasterKey>, KeyError> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(MasterKey::parse)
        .collect()
}

pub fn format_list(keys: &[MasterKey]) -> SecretString {
    let mut s = String::new();
    for k in keys {
        s.push_str(k.to_text().expose_secret());
        s.push('\n');
    }
    SecretString::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "EEK1A4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DUXMDP";

    fn k() -> MasterKey {
        MasterKey::from_bytes([7; 32])
    }

    #[test]
    fn text_form_vector() {
        let t = k().to_text();
        assert_eq!(t.expose_secret(), TEXT);
        assert_eq!(t.expose_secret().len(), 60);
    }

    #[test]
    fn parse_round_trip() {
        let p = MasterKey::parse(TEXT).unwrap();
        assert!(p.ct_eq(&k()));
        assert!(!p.ct_eq(&MasterKey::from_bytes([9; 32])));
        let list = format_list(&[k(), MasterKey::from_bytes([9; 32])]);
        let back = parse_list(list.expose_secret()).unwrap();
        assert_eq!(back.len(), 2);
        assert!(back[1].ct_eq(&MasterKey::from_bytes([9; 32])));
    }

    #[test]
    fn parse_rejects() {
        let err = |s: &str| MasterKey::parse(s).err();
        assert_eq!(
            err(&TEXT.replacen("EEK1", "EEK2", 1)),
            Some(KeyError::Prefix)
        );
        assert_eq!(err(&TEXT[..59]), Some(KeyError::Length));
        assert_eq!(err(&TEXT.replacen('A', "a", 2)), Some(KeyError::Alphabet));
        assert_eq!(
            err(&TEXT.replacen("OBY", "1BY", 1)),
            Some(KeyError::Alphabet)
        );
        let mut bad = TEXT.to_string();
        bad.pop();
        bad.push('A');
        assert_eq!(err(&bad), Some(KeyError::Checksum));
        assert!(MasterKey::parse(&format!("  {TEXT}\n")).is_ok());
    }

    #[test]
    fn key_id_vector() {
        assert_eq!(k().id(), "f2766e98");
    }

    #[test]
    fn generate_differs() {
        let (a, b) = (
            MasterKey::generate().unwrap(),
            MasterKey::generate().unwrap(),
        );
        assert!(!a.ct_eq(&b));
    }
}
