//! age scrypt file encryption and format.
//!
//! An env file is an age scrypt file whose plaintext starts with the inner
//! line `#ee1 <name>\n`, followed by arbitrary bytes. The passphrase is the
//! master key text. The passphrase slot `key.age` holds a key list.
#![allow(dead_code)]

use std::fmt;
use std::io::{Read, Write};

use age::secrecy::{ExposeSecret, SecretString};
use zeroize::Zeroizing;

use super::key::{self, MasterKey};

/// Largest content `seal` accepts and `open` returns.
pub const MAX_LEN: usize = 64 << 20;
/// Room for the inner line on top of `MAX_LEN`.
const MAX_INNER: usize = 4096;
const INNER: &[u8] = b"#ee1 ";
const FILE_FACTOR: u8 = 10;
const FILE_MAX_FACTOR: u8 = 12;
const SLOT_FACTOR: u8 = 18;
const SLOT_MAX_FACTOR: u8 = 20;

/// Why a file could not be sealed or opened. Never carries content.
#[derive(Clone, PartialEq, Eq)]
pub enum CryptError {
    TooLarge,
    Decrypt,
    Damaged,
    WorkFactor,
    NoInnerLine,
    Name { found: String },
}

impl fmt::Debug for CryptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for CryptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CryptError::TooLarge => write!(f, "content larger than {} MiB", MAX_LEN >> 20),
            CryptError::Decrypt => f.write_str("wrong key or passphrase"),
            CryptError::Damaged => f.write_str("file is damaged or not an age file"),
            CryptError::WorkFactor => f.write_str("scrypt work factor too high"),
            CryptError::NoInnerLine => f.write_str("not an ee file (no #ee1 line)"),
            CryptError::Name { found } => write!(f, "file belongs to env '{found}'"),
        }
    }
}

impl std::error::Error for CryptError {}

fn encrypt(plain: &[u8], pass: SecretString, factor: u8) -> Result<Vec<u8>, CryptError> {
    let mut r = age::scrypt::Recipient::new(pass);
    r.set_work_factor(factor);
    let enc = age::Encryptor::with_recipients(std::iter::once(&r as &dyn age::Recipient))
        .map_err(|_| CryptError::Damaged)?;
    let mut out = Vec::new();
    let mut w = enc.wrap_output(&mut out).map_err(|_| CryptError::Damaged)?;
    w.write_all(plain).map_err(|_| CryptError::Damaged)?;
    w.finish().map_err(|_| CryptError::Damaged)?;
    Ok(out)
}

enum Try {
    Ok(Zeroizing<Vec<u8>>),
    WrongKey,
    Fail(CryptError),
}

/// One `Decryptor` per passphrase: age stops at the first stanza error.
fn decrypt(file: &[u8], pass: SecretString, max_factor: u8, limit: usize) -> Try {
    let d = match age::Decryptor::new(file) {
        Ok(d) => d,
        Err(_) => return Try::Fail(CryptError::Damaged),
    };
    let mut id = age::scrypt::Identity::new(pass);
    id.set_max_work_factor(max_factor);
    let rd = match d.decrypt(std::iter::once(&id as &dyn age::Identity)) {
        Ok(rd) => rd,
        Err(age::DecryptError::DecryptionFailed) => return Try::WrongKey,
        Err(age::DecryptError::ExcessiveWork { .. }) => {
            return Try::Fail(CryptError::WorkFactor);
        }
        Err(_) => return Try::Fail(CryptError::Damaged),
    };
    // Ciphertext is never shorter than the plaintext: no reallocation, so
    // no stray plaintext copies outside the zeroized buffer.
    let mut buf = Zeroizing::new(Vec::with_capacity(file.len().min(limit + 1)));
    match rd.take(limit as u64 + 1).read_to_end(&mut buf) {
        Ok(_) if buf.len() > limit => Try::Fail(CryptError::TooLarge),
        Ok(_) => Try::Ok(buf),
        Err(_) => Try::Fail(CryptError::Damaged),
    }
}

/// Encrypts `content` for env `name` and checks the result opens again.
pub fn seal(name: &str, content: &[u8], key: &MasterKey) -> Result<Vec<u8>, CryptError> {
    if content.len() > MAX_LEN {
        return Err(CryptError::TooLarge);
    }
    let mut plain = Zeroizing::new(Vec::with_capacity(
        INNER.len() + name.len() + 1 + content.len(),
    ));
    plain.extend_from_slice(INNER);
    plain.extend_from_slice(name.as_bytes());
    plain.push(b'\n');
    plain.extend_from_slice(content);
    let out = encrypt(&plain, key.to_text(), FILE_FACTOR)?;
    let (back, _) = open(name, &out, std::slice::from_ref(key))?;
    if back[..] != content[..] {
        return Err(CryptError::Damaged);
    }
    Ok(out)
}

/// Decrypts an env file with the first key that fits; returns the content
/// (inner line stripped) and the index of that key.
pub fn open(
    name: &str,
    file: &[u8],
    keys: &[MasterKey],
) -> Result<(Zeroizing<Vec<u8>>, usize), CryptError> {
    for (i, k) in keys.iter().enumerate() {
        match decrypt(file, k.to_text(), FILE_MAX_FACTOR, MAX_LEN + MAX_INNER) {
            Try::WrongKey => continue,
            Try::Fail(e) => return Err(e),
            Try::Ok(mut buf) => {
                let Some(nl) = buf.iter().position(|b| *b == b'\n') else {
                    return Err(CryptError::NoInnerLine);
                };
                let Some(found) = buf[..nl].strip_prefix(INNER) else {
                    return Err(CryptError::NoInnerLine);
                };
                if found != name.as_bytes() {
                    let found = String::from_utf8_lossy(found).into_owned();
                    return Err(CryptError::Name { found });
                }
                if buf.len() - nl - 1 > MAX_LEN {
                    return Err(CryptError::TooLarge);
                }
                buf.drain(..=nl);
                return Ok((buf, i));
            }
        }
    }
    Err(CryptError::Decrypt)
}

/// Encrypts a key list under a passphrase (work factor 18).
pub fn seal_slot(keys: &[MasterKey], pass: &SecretString) -> Result<Vec<u8>, CryptError> {
    let list = key::format_list(keys);
    encrypt(list.expose_secret().as_bytes(), pass.clone(), SLOT_FACTOR)
}

/// Decrypts a passphrase slot (work factor at most 20).
pub fn open_slot(file: &[u8], pass: &SecretString) -> Result<Vec<MasterKey>, CryptError> {
    match decrypt(file, pass.clone(), SLOT_MAX_FACTOR, MAX_INNER * 16) {
        Try::WrongKey => Err(CryptError::Decrypt),
        Try::Fail(e) => Err(e),
        Try::Ok(buf) => {
            let text = std::str::from_utf8(&buf).map_err(|_| CryptError::Damaged)?;
            key::parse_list(text).map_err(|_| CryptError::Damaged)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::env::key::MasterKey;
    use age::secrecy::SecretString;
    use std::io::Write;

    fn k() -> MasterKey {
        MasterKey::from_bytes([7; 32])
    }

    fn k2() -> MasterKey {
        MasterKey::from_bytes([9; 32])
    }

    fn raw_seal(plain: &[u8], pass: SecretString, factor: u8) -> Vec<u8> {
        let mut r = age::scrypt::Recipient::new(pass);
        r.set_work_factor(factor);
        let enc =
            age::Encryptor::with_recipients(std::iter::once(&r as &dyn age::Recipient)).unwrap();
        let mut out = Vec::new();
        let mut w = enc.wrap_output(&mut out).unwrap();
        w.write_all(plain).unwrap();
        w.finish().unwrap();
        out
    }

    fn err(r: Result<(Zeroizing<Vec<u8>>, usize), CryptError>) -> CryptError {
        match r {
            Ok(_) => panic!("expected an error"),
            Err(e) => e,
        }
    }

    #[test]
    fn round_trip() {
        let file = seal("prod", b"export A=1\n", &k()).unwrap();
        let (pt, i) = open("prod", &file, &[k()]).unwrap();
        assert_eq!(&pt[..], b"export A=1\n");
        assert_eq!(i, 0);
        assert!(file.starts_with(b"age-encryption.org/v1\n-> scrypt "));
        let stanza = file.split(|b| *b == b'\n').nth(1).unwrap();
        assert!(stanza.ends_with(b" 10"));
    }

    #[test]
    fn second_key_opens() {
        let file = seal("prod", b"export A=1\n", &k()).unwrap();
        let (_, i) = open("prod", &file, &[k2(), k()]).unwrap();
        assert_eq!(i, 1);
    }

    #[test]
    fn wrong_key() {
        let file = seal("prod", b"export A=1\n", &k()).unwrap();
        assert_eq!(err(open("prod", &file, &[k2()])), CryptError::Decrypt);
    }

    #[test]
    fn flipped_header() {
        let mut file = seal("prod", b"export A=1\n", &k()).unwrap();
        // byte 40 is inside the base64 salt: swap in another valid character
        file[40] = if file[40] == b'A' { b'B' } else { b'A' };
        assert_eq!(err(open("prod", &file, &[k()])), CryptError::Decrypt);
    }

    #[test]
    fn flipped_payload() {
        let mut file = seal("prod", b"export A=1\n", &k()).unwrap();
        *file.last_mut().unwrap() ^= 1;
        assert_eq!(err(open("prod", &file, &[k()])), CryptError::Damaged);
    }

    #[test]
    fn truncated() {
        let file = seal("prod", b"export A=1\n", &k()).unwrap();
        let short = &file[..file.len() - 10];
        assert_eq!(err(open("prod", short, &[k()])), CryptError::Damaged);
    }

    #[test]
    fn empty_input() {
        assert_eq!(err(open("prod", b"", &[k()])), CryptError::Damaged);
    }

    #[test]
    fn swapped_name() {
        let file = seal("prod", b"export A=1\n", &k()).unwrap();
        assert_eq!(
            err(open("staging", &file, &[k()])),
            CryptError::Name {
                found: "prod".into()
            }
        );
    }

    #[test]
    fn no_inner_line() {
        let file = raw_seal(b"export A=1", k().to_text(), 10);
        assert_eq!(err(open("prod", &file, &[k()])), CryptError::NoInnerLine);
    }

    #[test]
    fn high_work_factor() {
        let file = raw_seal(b"#ee1 prod\nexport A=1\n", k().to_text(), 18);
        let t = std::time::Instant::now();
        assert_eq!(err(open("prod", &file, &[k()])), CryptError::WorkFactor);
        assert!(t.elapsed() < std::time::Duration::from_millis(100));
    }

    #[test]
    fn binary_round_trip() {
        let content = b"A=\x00\xff\xfe\n\x00x\xc3\x28";
        let file = seal("bin", content, &k()).unwrap();
        let (pt, _) = open("bin", &file, &[k()]).unwrap();
        assert_eq!(&pt[..], &content[..]);
    }

    #[test]
    fn limits() {
        let big = vec![b'a'; MAX_LEN + 1];
        assert_eq!(seal("big", &big, &k()).err(), Some(CryptError::TooLarge));
    }

    #[test]
    fn empty_content_ok() {
        let file = seal("e", b"", &k()).unwrap();
        let (pt, i) = open("e", &file, &[k()]).unwrap();
        assert!(pt.is_empty());
        assert_eq!(i, 0);
    }

    #[test]
    fn slot_round_trip() {
        let pass = SecretString::from("correct horse".to_string());
        let file = seal_slot(&[k(), k2()], &pass).unwrap();
        let keys = open_slot(&file, &pass).unwrap();
        assert_eq!(keys.len(), 2);
        assert!(keys[0].ct_eq(&k()));
        assert!(keys[1].ct_eq(&k2()));
        let wrong = SecretString::from("wrong".to_string());
        assert_eq!(open_slot(&file, &wrong).err(), Some(CryptError::Decrypt));
    }
}
