//! Dev generators (plan palette-7 F15): `uuid`, `uuid7`, `sha256 x`, `md5 x`, `b64 x`, `b64d x`,
//! `url x`, `jwt x`, `json x`. Pure except the random/clock inputs of the UUIDs.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use palette_core::proto::Item;
use sha2::{Digest, Sha256};

use super::item;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn uuid_fmt(b: [u8; 16]) -> String {
    let h = hex(&b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// RFC 9562 v4 from 16 random bytes.
pub fn uuid4_from(mut b: [u8; 16]) -> String {
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid_fmt(b)
}

/// RFC 9562 v7: 48-bit unix ms, then random.
pub fn uuid7_from(ms: u64, mut b: [u8; 16]) -> String {
    b[..6].copy_from_slice(&ms.to_be_bytes()[2..]);
    b[6] = (b[6] & 0x0f) | 0x70;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid_fmt(b)
}

pub fn sha256_hex(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}

/// RFC 1321, own implementation (no new dependency).
pub fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32)
        .collect();
    let (mut a0, mut b0, mut c0, mut d0) =
        (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((input.len() as u64).wrapping_mul(8)).to_le_bytes());
    for chunk in msg.chunks(64) {
        let m: Vec<u32> = chunk
            .chunks(4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = Vec::new();
    for v in [a0, b0, c0, d0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    hex(&out)
}

pub fn url_encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// Header and payload of a JWT as pretty JSON. The signature is never checked.
pub fn jwt_decode(token: &str) -> Option<(String, String)> {
    let mut parts = token.trim().split('.');
    let (h, p) = (parts.next()?, parts.next()?);
    let dec = |s: &str| -> Option<String> {
        let b = URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok()?;
        let v: serde_json::Value = serde_json::from_slice(&b).ok()?;
        serde_json::to_string_pretty(&v).ok()
    };
    Some((dec(h)?, dec(p)?))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn random16() -> [u8; 16] {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b
}

fn row(id: &str, value: String, what: &str) -> Vec<Item> {
    vec![item(id, value, what.to_string())]
}

/// Rows for a generator keyword; empty when `text` is none.
pub fn generator_items(text: &str) -> Vec<Item> {
    let t = text.trim();
    let (cmd, arg) = match t.split_once(char::is_whitespace) {
        Some((c, a)) => (c.to_lowercase(), a.trim()),
        None => (t.to_lowercase(), ""),
    };
    match (cmd.as_str(), arg.is_empty()) {
        ("uuid", true) => row("uuid", uuid4_from(random16()), "UUID v4"),
        ("uuid7", true) => row("uuid7", uuid7_from(now_ms(), random16()), "UUID v7"),
        ("sha256", false) => row("sha256", sha256_hex(arg), "SHA-256"),
        ("md5", false) => row("md5", md5_hex(arg.as_bytes()), "MD5 (not for security)"),
        ("b64", false) => row("b64", STANDARD.encode(arg), "Base64"),
        ("b64d", false) => match STANDARD
            .decode(arg)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
        {
            Some(s) => row("b64d", s, "Base64 decoded"),
            None => Vec::new(),
        },
        ("url", false) => row("url", url_encode(arg), "URL-encoded"),
        ("jwt", false) => match jwt_decode(arg) {
            Some((h, p)) => {
                let mut v = row("jwt-payload", p, "JWT payload (signature not verified)");
                v.extend(row("jwt-header", h, "JWT header"));
                v
            }
            None => Vec::new(),
        },
        ("json", false) => match serde_json::from_str::<serde_json::Value>(arg) {
            Ok(v) => {
                let mut r = row(
                    "json-pretty",
                    serde_json::to_string_pretty(&v).unwrap_or_default(),
                    "JSON pretty",
                );
                r.extend(row("json-min", v.to_string(), "JSON minified"));
                r
            }
            Err(_) => Vec::new(),
        },
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(q: &str) -> String {
        generator_items(q).remove(0).title
    }

    #[test]
    fn generators_table() {
        assert_eq!(
            first("sha256 abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(first("md5 abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(first("b64 hello"), "aGVsbG8=");
        assert_eq!(first("b64d aGVsbG8="), "hello");
        assert_eq!(first("url a b&c/é"), "a%20b%26c%2F%C3%A9");
        assert_eq!(
            first("json {\"a\":[1,2]}"),
            "{\n  \"a\": [\n    1,\n    2\n  ]\n}"
        );
        assert_eq!(generator_items("json {\"a\": 1}")[1].title, "{\"a\":1}");
        assert_eq!(
            uuid4_from([0xff; 16]),
            "ffffffff-ffff-4fff-bfff-ffffffffffff"
        );
        assert_eq!(
            uuid7_from(0x0123_4567_89ab, [0; 16]),
            "01234567-89ab-7000-8000-000000000000"
        );
        let u = first("uuid");
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert_eq!(&first("uuid7")[14..15], "7");
        assert!(generator_items("sha256").is_empty() && generator_items("uuid x").is_empty());
    }

    #[test]
    fn jwt_decode_no_verify_note() {
        // header {"alg":"HS256","typ":"JWT"}, payload {"sub":"1"}, garbage signature
        let tok = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxIn0.not-checked";
        let rows = generator_items(&format!("jwt {tok}"));
        assert!(
            rows[0]
                .subtitle
                .as_deref()
                .unwrap()
                .contains("not verified")
        );
        assert!(rows[0].title.contains("\"sub\": \"1\""));
        assert!(rows[1].title.contains("HS256"));
        assert!(generator_items("jwt nope").is_empty());
    }
}
