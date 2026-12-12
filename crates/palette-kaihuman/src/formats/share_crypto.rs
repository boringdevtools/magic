//! Share-link crypto (REF formats/share/crypto.ts). Owner: E2 (docs/plans/kh-cli-plan.md
//! section 7). Blob = iv (12 bytes) || AES-256-GCM ciphertext+tag; key (32 bytes) and token
//! (16 bytes) are base64url without padding. The key lives only in the URL fragment.

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

pub const WRONG_KEY: &str = "Wrong key or damaged file";

pub fn b64url_encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn is_b64url(text: &str) -> bool {
    text.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `None` for characters outside `[A-Za-z0-9_-]` or an impossible length.
pub fn b64url_decode(text: &str) -> Option<Vec<u8>> {
    if !is_b64url(text) {
        return None;
    }
    URL_SAFE_NO_PAD.decode(text).ok()
}

fn random_b64url(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("OS random source");
    b64url_encode(&b)
}

/// 32 random bytes, 43 characters.
pub fn new_share_key() -> String {
    random_b64url(32)
}

/// 16 random bytes, 22 characters.
pub fn new_share_token() -> String {
    random_b64url(16)
}

fn key_bytes(key: &str) -> Option<[u8; 32]> {
    b64url_decode(key)?.try_into().ok()
}

/// Encrypts with a fresh IV. A key that is not 32 bytes is an error (no AES-128 downgrade).
pub fn encrypt_share_blob(plain: &[u8], key: &str) -> Result<Vec<u8>, String> {
    let raw = key_bytes(key).ok_or("Invalid share key")?;
    let mut iv = [0u8; 12];
    getrandom::fill(&mut iv).expect("OS random source");
    let ct = Aes256Gcm::new_from_slice(&raw)
        .expect("32-byte key")
        .encrypt(Nonce::from_slice(&iv), plain)
        .map_err(|_| "encryption failed".to_string())?;
    let mut out = iv.to_vec();
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Every failure reads [`WRONG_KEY`].
pub fn decrypt_share_blob(blob: &[u8], key: &str) -> Result<Vec<u8>, String> {
    let raw = key_bytes(key).ok_or(WRONG_KEY)?;
    if blob.len() < 12 {
        return Err(WRONG_KEY.into());
    }
    Aes256Gcm::new_from_slice(&raw)
        .expect("32-byte key")
        .decrypt(Nonce::from_slice(&blob[..12]), &blob[12..])
        .map_err(|_| WRONG_KEY.into())
}

/// `<host without trailing slash>/d/<token>#<key>`.
pub fn share_url(host: &str, token: &str, key: &str) -> String {
    format!("{}/d/{token}#{key}", host.strip_suffix('/').unwrap_or(host))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareUrl {
    /// The origin: `scheme://host[:port]`.
    pub host: String,
    pub token: String,
    pub key: String,
}

/// http(s) URL with path `/d/<token>` and a 43-character key fragment; else `None`. The query
/// is ignored, as `URL.pathname` does.
pub fn parse_share_url(url: &str) -> Option<ShareUrl> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let (before_hash, key) = rest.split_once('#')?;
    let end = before_hash.find(['/', '?']).unwrap_or(before_hash.len());
    let (authority, path_query) = before_hash.split_at(end);
    if authority.is_empty() || authority.contains('@') || authority.contains(char::is_whitespace) {
        return None;
    }
    let path = path_query.split('?').next().unwrap_or("");
    let token = path.strip_prefix("/d/")?;
    if token.is_empty() || !is_b64url(token) || key.len() != 43 || !is_b64url(key) {
        return None;
    }
    let host = authority.to_ascii_lowercase();
    let default_port = if scheme == "https" { ":443" } else { ":80" };
    let host = host.strip_suffix(default_port).unwrap_or(&host);
    Some(ShareUrl {
        host: format!("{scheme}://{host}"),
        token: token.to_string(),
        key: key.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_b64url(s: &str, len: usize) -> bool {
        s.len() == len && is_b64url(s)
    }

    #[test]
    fn generates_keys_and_tokens_of_the_right_shape() {
        assert!(all_b64url(&new_share_key(), 43));
        assert!(all_b64url(&new_share_token(), 22));
    }

    #[test]
    fn round_trips_and_rejects_wrong_key_or_tampering() {
        let key = new_share_key();
        let plain = b"%PDF-1.7 hello";
        let blob = encrypt_share_blob(plain, &key).unwrap();
        assert_eq!(blob.len(), plain.len() + 28);
        assert_eq!(decrypt_share_blob(&blob, &key).unwrap(), plain);
        assert_eq!(
            decrypt_share_blob(&blob, &new_share_key()).unwrap_err(),
            WRONG_KEY
        );
        let mut bad = blob.clone();
        bad[20] ^= 1;
        assert_eq!(decrypt_share_blob(&bad, &key).unwrap_err(), WRONG_KEY);
    }

    #[test]
    fn uses_a_fresh_iv_per_encryption() {
        let key = new_share_key();
        let a = encrypt_share_blob(&[1, 2, 3], &key).unwrap();
        let b = encrypt_share_blob(&[1, 2, 3], &key).unwrap();
        assert_ne!(a[..12], b[..12]);
    }

    #[test]
    fn rejects_keys_that_are_not_32_bytes() {
        let short = b64url_encode(&[0u8; 16]);
        let blob = encrypt_share_blob(&[1], &new_share_key()).unwrap();
        assert_eq!(
            encrypt_share_blob(&[1], &short).unwrap_err(),
            "Invalid share key"
        );
        assert!(encrypt_share_blob(&[1], "a+b").is_err());
        assert_eq!(decrypt_share_blob(&blob, &short).unwrap_err(), WRONG_KEY);
        assert_eq!(decrypt_share_blob(&blob, "%%%").unwrap_err(), WRONG_KEY);
        assert_eq!(
            decrypt_share_blob(&[0u8; 5], &new_share_key()).unwrap_err(),
            WRONG_KEY
        );
    }

    #[test]
    fn builds_and_parses_share_urls() {
        let key = new_share_key();
        let token = "t".repeat(22);
        assert_eq!(
            share_url("https://docs.kaihuman.com/", &token, &key),
            format!("https://docs.kaihuman.com/d/{token}#{key}")
        );
        let want = Some(ShareUrl {
            host: "https://x.test".into(),
            token: "abc".into(),
            key: key.clone(),
        });
        assert_eq!(
            parse_share_url(&share_url("https://x.test/", "abc", &key)),
            want
        );
        assert_eq!(
            parse_share_url(&format!("https://x.test/d/abc?q=1#{key}")),
            want
        );
        assert_eq!(parse_share_url(&format!("ftp://x.test/d/abc#{key}")), None);
        assert_eq!(parse_share_url("https://x.test/d/abc#short"), None);
        assert_eq!(parse_share_url("https://x.test/d/abc"), None);
        assert_eq!(parse_share_url("https://x.test/other/abc#k"), None);
        assert_eq!(parse_share_url("not a url"), None);
        assert_eq!(
            parse_share_url(&format!("http://127.0.0.1:8080/d/abc#{key}"))
                .unwrap()
                .host,
            "http://127.0.0.1:8080"
        );
    }

    #[test]
    fn base64url_round_trips_and_rejects_invalid_characters() {
        let bytes = [0u8, 255, 62, 63];
        assert_eq!(b64url_encode(&bytes), "AP8-Pw");
        assert_eq!(b64url_decode("AP8-Pw").unwrap(), bytes);
        for n in [1usize, 2, 32] {
            let b: Vec<u8> = (0..n).map(|i| 255 - i as u8).collect();
            assert_eq!(b64url_decode(&b64url_encode(&b)).unwrap(), b);
        }
        assert_eq!(b64url_encode(&[0u8; 32]).len(), 43);
        assert_eq!(b64url_decode("ab+/"), None);
        assert_eq!(b64url_decode("a b"), None);
    }
}
