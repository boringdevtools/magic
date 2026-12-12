//! `.enc` files (REF core utils/crypto.ts; layout in kh-cli-plan section 9). Owner: E2
//! (docs/plans/kh-cli-plan.md section 7).
//!
//! PBKDF2-HMAC-SHA256 (100 000 iterations, 16-byte salt) -> AES-256-GCM (12-byte IV, tag
//! appended, no AAD); plaintext UTF-8. File body = base64 of `<saltHex>:<ivHex>:<cipherHex>`.
//! [`decrypt`] also reads `kh2:pbkdf2-sha256:<iter>:<salt>:<iv>:<ct>` and unwrapped input;
//! nothing writes `kh2`. Deviation: the passphrase NFC step composes Latin letters with
//! combining marks only (U+00C0..U+024F, U+1E00..U+1EFF), since the crate has no Unicode
//! normalisation dependency; the raw passphrase is still tried second, as in TS.

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine;
use base64::engine::DecodePaddingMode;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD};

const LEGACY_ITERATIONS: u32 = 100_000;
const KH2_MIN_ITERATIONS: u32 = 100_000;
const KH2_MAX_ITERATIONS: u32 = 5_000_000;
const KH2_KDF: &str = "pbkdf2-sha256";

/// Why a file did not open. `Format` = not an `.enc` body; `Wrong` = passphrase or damage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncError {
    Format(String),
    Wrong,
}

impl std::fmt::Display for EncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EncError::Format(m) => f.write_str(m),
            EncError::Wrong => f.write_str("wrong passphrase or damaged file"),
        }
    }
}

struct Envelope {
    iterations: u32,
    salt: Vec<u8>,
    iv: Vec<u8>,
    cipher: Vec<u8>,
}

fn derive(password: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(password.as_bytes(), salt, iterations, &mut key);
    key
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("OS random source");
    b
}

/// Encrypts with fresh salt and IV; returns the file body (base64, no newline).
pub fn encrypt(text: &str, password: &str) -> String {
    encrypt_with(text, password, random::<16>(), random::<12>())
}

fn encrypt_with(text: &str, password: &str, salt: [u8; 16], iv: [u8; 12]) -> String {
    let key = derive(password, &salt, LEGACY_ITERATIONS);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .expect("32-byte key")
        .encrypt(Nonce::from_slice(&iv), text.as_bytes())
        .expect("AES-GCM encrypt");
    STANDARD.encode(format!("{}:{}:{}", hex(&salt), hex(&iv), hex(&cipher)))
}

/// `atob`: padding optional, ASCII whitespace ignored.
fn atob(s: &str) -> Option<String> {
    let lenient = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let clean: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let bytes = lenient.decode(clean).ok()?;
    // atob yields Latin-1 code units; the envelope is ASCII.
    Some(bytes.into_iter().map(char::from).collect())
}

fn parse_envelope(input: &str) -> Result<Envelope, EncError> {
    let mut text = input.trim().to_string();
    if !text.contains(':') {
        text = atob(&text).ok_or_else(|| {
            EncError::Format(
                "Invalid encrypted format. Expected base64 or salt:iv:ciphertext.".into(),
            )
        })?;
    }
    let parts: Vec<&str> = text.split(':').collect();
    if parts[0] == "kh2" {
        return parse_kh2(&parts);
    }
    let bad = || {
        EncError::Format(
            "Invalid encrypted format. The file is corrupted, empty, or not encrypted. Expected salt:iv:ciphertext."
                .into(),
        )
    };
    if parts.len() != 3 {
        return Err(bad());
    }
    Ok(Envelope {
        iterations: LEGACY_ITERATIONS,
        salt: unhex(parts[0]).ok_or_else(bad)?,
        iv: unhex(parts[1]).ok_or_else(bad)?,
        cipher: unhex(parts[2]).ok_or_else(bad)?,
    })
}

fn parse_kh2(parts: &[&str]) -> Result<Envelope, EncError> {
    let f = |m: &str| EncError::Format(m.to_string());
    if parts.len() != 6 {
        return Err(f(
            "Invalid encrypted format. Expected kh2:kdf:iterations:salt:iv:ciphertext.",
        ));
    }
    let (kdf, iter, salt, iv, ct) = (parts[1], parts[2], parts[3], parts[4], parts[5]);
    if kdf != KH2_KDF {
        let short: String = kdf.chars().take(32).collect();
        return Err(EncError::Format(format!(
            "Unsupported encryption KDF: {short}"
        )));
    }
    // `/^[1-9][0-9]{0,8}$/`
    let digits = !iter.is_empty()
        && iter.len() <= 9
        && !iter.starts_with('0')
        && iter.bytes().all(|b| b.is_ascii_digit());
    let iterations = if digits {
        iter.parse::<u32>().ok()
    } else {
        None
    };
    let iterations = iterations
        .filter(|n| (KH2_MIN_ITERATIONS..=KH2_MAX_ITERATIONS).contains(n))
        .ok_or_else(|| f("Invalid encrypted format. Iteration count out of range."))?;
    let salt = unhex(salt)
        .filter(|s| s.len() >= 16)
        .ok_or_else(|| f("Invalid encrypted salt."))?;
    let iv = unhex(iv)
        .filter(|s| s.len() == 12)
        .ok_or_else(|| f("Invalid encrypted IV."))?;
    let cipher = unhex(ct)
        .filter(|s| s.len() >= 16)
        .ok_or_else(|| f("Invalid ciphertext."))?;
    Ok(Envelope {
        iterations,
        salt,
        iv,
        cipher,
    })
}

fn decrypt_with(e: &Envelope, password: &str) -> Result<String, EncError> {
    if e.iv.len() != 12 {
        return Err(EncError::Wrong);
    }
    let key = derive(password, &e.salt, e.iterations);
    let plain = Aes256Gcm::new_from_slice(&key)
        .expect("32-byte key")
        .decrypt(Nonce::from_slice(&e.iv), e.cipher.as_slice())
        .map_err(|_| EncError::Wrong)?;
    // TextDecoder: invalid UTF-8 becomes U+FFFD.
    Ok(String::from_utf8_lossy(&plain).into_owned())
}

/// Opens an `.enc` body: NFC passphrase first, then the raw one when it differs.
pub fn decrypt(body: &str, password: &str) -> Result<String, EncError> {
    let envelope = parse_envelope(body)?;
    let normalized = nfc_latin(password);
    match decrypt_with(&envelope, &normalized) {
        Err(e) if normalized == password => Err(e),
        Err(_) => decrypt_with(&envelope, password),
        ok => ok,
    }
}

/// (base, combining mark, composed), sorted: Latin canonical pairs (see module doc).
const COMPOSE: &[(char, char, char)] = &[
    ('\u{41}', '\u{300}', '\u{c0}'),
    ('\u{41}', '\u{301}', '\u{c1}'),
    ('\u{41}', '\u{302}', '\u{c2}'),
    ('\u{41}', '\u{303}', '\u{c3}'),
    ('\u{41}', '\u{304}', '\u{100}'),
    ('\u{41}', '\u{306}', '\u{102}'),
    ('\u{41}', '\u{307}', '\u{226}'),
    ('\u{41}', '\u{308}', '\u{c4}'),
    ('\u{41}', '\u{309}', '\u{1ea2}'),
    ('\u{41}', '\u{30a}', '\u{c5}'),
    ('\u{41}', '\u{30c}', '\u{1cd}'),
    ('\u{41}', '\u{30f}', '\u{200}'),
    ('\u{41}', '\u{311}', '\u{202}'),
    ('\u{41}', '\u{323}', '\u{1ea0}'),
    ('\u{41}', '\u{325}', '\u{1e00}'),
    ('\u{41}', '\u{328}', '\u{104}'),
    ('\u{42}', '\u{307}', '\u{1e02}'),
    ('\u{42}', '\u{323}', '\u{1e04}'),
    ('\u{42}', '\u{331}', '\u{1e06}'),
    ('\u{43}', '\u{301}', '\u{106}'),
    ('\u{43}', '\u{302}', '\u{108}'),
    ('\u{43}', '\u{307}', '\u{10a}'),
    ('\u{43}', '\u{30c}', '\u{10c}'),
    ('\u{43}', '\u{327}', '\u{c7}'),
    ('\u{44}', '\u{307}', '\u{1e0a}'),
    ('\u{44}', '\u{30c}', '\u{10e}'),
    ('\u{44}', '\u{323}', '\u{1e0c}'),
    ('\u{44}', '\u{327}', '\u{1e10}'),
    ('\u{44}', '\u{32d}', '\u{1e12}'),
    ('\u{44}', '\u{331}', '\u{1e0e}'),
    ('\u{45}', '\u{300}', '\u{c8}'),
    ('\u{45}', '\u{301}', '\u{c9}'),
    ('\u{45}', '\u{302}', '\u{ca}'),
    ('\u{45}', '\u{303}', '\u{1ebc}'),
    ('\u{45}', '\u{304}', '\u{112}'),
    ('\u{45}', '\u{306}', '\u{114}'),
    ('\u{45}', '\u{307}', '\u{116}'),
    ('\u{45}', '\u{308}', '\u{cb}'),
    ('\u{45}', '\u{309}', '\u{1eba}'),
    ('\u{45}', '\u{30c}', '\u{11a}'),
    ('\u{45}', '\u{30f}', '\u{204}'),
    ('\u{45}', '\u{311}', '\u{206}'),
    ('\u{45}', '\u{323}', '\u{1eb8}'),
    ('\u{45}', '\u{327}', '\u{228}'),
    ('\u{45}', '\u{328}', '\u{118}'),
    ('\u{45}', '\u{32d}', '\u{1e18}'),
    ('\u{45}', '\u{330}', '\u{1e1a}'),
    ('\u{46}', '\u{307}', '\u{1e1e}'),
    ('\u{47}', '\u{301}', '\u{1f4}'),
    ('\u{47}', '\u{302}', '\u{11c}'),
    ('\u{47}', '\u{304}', '\u{1e20}'),
    ('\u{47}', '\u{306}', '\u{11e}'),
    ('\u{47}', '\u{307}', '\u{120}'),
    ('\u{47}', '\u{30c}', '\u{1e6}'),
    ('\u{47}', '\u{327}', '\u{122}'),
    ('\u{48}', '\u{302}', '\u{124}'),
    ('\u{48}', '\u{307}', '\u{1e22}'),
    ('\u{48}', '\u{308}', '\u{1e26}'),
    ('\u{48}', '\u{30c}', '\u{21e}'),
    ('\u{48}', '\u{323}', '\u{1e24}'),
    ('\u{48}', '\u{327}', '\u{1e28}'),
    ('\u{48}', '\u{32e}', '\u{1e2a}'),
    ('\u{49}', '\u{300}', '\u{cc}'),
    ('\u{49}', '\u{301}', '\u{cd}'),
    ('\u{49}', '\u{302}', '\u{ce}'),
    ('\u{49}', '\u{303}', '\u{128}'),
    ('\u{49}', '\u{304}', '\u{12a}'),
    ('\u{49}', '\u{306}', '\u{12c}'),
    ('\u{49}', '\u{307}', '\u{130}'),
    ('\u{49}', '\u{308}', '\u{cf}'),
    ('\u{49}', '\u{309}', '\u{1ec8}'),
    ('\u{49}', '\u{30c}', '\u{1cf}'),
    ('\u{49}', '\u{30f}', '\u{208}'),
    ('\u{49}', '\u{311}', '\u{20a}'),
    ('\u{49}', '\u{323}', '\u{1eca}'),
    ('\u{49}', '\u{328}', '\u{12e}'),
    ('\u{49}', '\u{330}', '\u{1e2c}'),
    ('\u{4a}', '\u{302}', '\u{134}'),
    ('\u{4b}', '\u{301}', '\u{1e30}'),
    ('\u{4b}', '\u{30c}', '\u{1e8}'),
    ('\u{4b}', '\u{323}', '\u{1e32}'),
    ('\u{4b}', '\u{327}', '\u{136}'),
    ('\u{4b}', '\u{331}', '\u{1e34}'),
    ('\u{4c}', '\u{301}', '\u{139}'),
    ('\u{4c}', '\u{30c}', '\u{13d}'),
    ('\u{4c}', '\u{323}', '\u{1e36}'),
    ('\u{4c}', '\u{327}', '\u{13b}'),
    ('\u{4c}', '\u{32d}', '\u{1e3c}'),
    ('\u{4c}', '\u{331}', '\u{1e3a}'),
    ('\u{4d}', '\u{301}', '\u{1e3e}'),
    ('\u{4d}', '\u{307}', '\u{1e40}'),
    ('\u{4d}', '\u{323}', '\u{1e42}'),
    ('\u{4e}', '\u{300}', '\u{1f8}'),
    ('\u{4e}', '\u{301}', '\u{143}'),
    ('\u{4e}', '\u{303}', '\u{d1}'),
    ('\u{4e}', '\u{307}', '\u{1e44}'),
    ('\u{4e}', '\u{30c}', '\u{147}'),
    ('\u{4e}', '\u{323}', '\u{1e46}'),
    ('\u{4e}', '\u{327}', '\u{145}'),
    ('\u{4e}', '\u{32d}', '\u{1e4a}'),
    ('\u{4e}', '\u{331}', '\u{1e48}'),
    ('\u{4f}', '\u{300}', '\u{d2}'),
    ('\u{4f}', '\u{301}', '\u{d3}'),
    ('\u{4f}', '\u{302}', '\u{d4}'),
    ('\u{4f}', '\u{303}', '\u{d5}'),
    ('\u{4f}', '\u{304}', '\u{14c}'),
    ('\u{4f}', '\u{306}', '\u{14e}'),
    ('\u{4f}', '\u{307}', '\u{22e}'),
    ('\u{4f}', '\u{308}', '\u{d6}'),
    ('\u{4f}', '\u{309}', '\u{1ece}'),
    ('\u{4f}', '\u{30b}', '\u{150}'),
    ('\u{4f}', '\u{30c}', '\u{1d1}'),
    ('\u{4f}', '\u{30f}', '\u{20c}'),
    ('\u{4f}', '\u{311}', '\u{20e}'),
    ('\u{4f}', '\u{31b}', '\u{1a0}'),
    ('\u{4f}', '\u{323}', '\u{1ecc}'),
    ('\u{4f}', '\u{328}', '\u{1ea}'),
    ('\u{50}', '\u{301}', '\u{1e54}'),
    ('\u{50}', '\u{307}', '\u{1e56}'),
    ('\u{52}', '\u{301}', '\u{154}'),
    ('\u{52}', '\u{307}', '\u{1e58}'),
    ('\u{52}', '\u{30c}', '\u{158}'),
    ('\u{52}', '\u{30f}', '\u{210}'),
    ('\u{52}', '\u{311}', '\u{212}'),
    ('\u{52}', '\u{323}', '\u{1e5a}'),
    ('\u{52}', '\u{327}', '\u{156}'),
    ('\u{52}', '\u{331}', '\u{1e5e}'),
    ('\u{53}', '\u{301}', '\u{15a}'),
    ('\u{53}', '\u{302}', '\u{15c}'),
    ('\u{53}', '\u{307}', '\u{1e60}'),
    ('\u{53}', '\u{30c}', '\u{160}'),
    ('\u{53}', '\u{323}', '\u{1e62}'),
    ('\u{53}', '\u{326}', '\u{218}'),
    ('\u{53}', '\u{327}', '\u{15e}'),
    ('\u{54}', '\u{307}', '\u{1e6a}'),
    ('\u{54}', '\u{30c}', '\u{164}'),
    ('\u{54}', '\u{323}', '\u{1e6c}'),
    ('\u{54}', '\u{326}', '\u{21a}'),
    ('\u{54}', '\u{327}', '\u{162}'),
    ('\u{54}', '\u{32d}', '\u{1e70}'),
    ('\u{54}', '\u{331}', '\u{1e6e}'),
    ('\u{55}', '\u{300}', '\u{d9}'),
    ('\u{55}', '\u{301}', '\u{da}'),
    ('\u{55}', '\u{302}', '\u{db}'),
    ('\u{55}', '\u{303}', '\u{168}'),
    ('\u{55}', '\u{304}', '\u{16a}'),
    ('\u{55}', '\u{306}', '\u{16c}'),
    ('\u{55}', '\u{308}', '\u{dc}'),
    ('\u{55}', '\u{309}', '\u{1ee6}'),
    ('\u{55}', '\u{30a}', '\u{16e}'),
    ('\u{55}', '\u{30b}', '\u{170}'),
    ('\u{55}', '\u{30c}', '\u{1d3}'),
    ('\u{55}', '\u{30f}', '\u{214}'),
    ('\u{55}', '\u{311}', '\u{216}'),
    ('\u{55}', '\u{31b}', '\u{1af}'),
    ('\u{55}', '\u{323}', '\u{1ee4}'),
    ('\u{55}', '\u{324}', '\u{1e72}'),
    ('\u{55}', '\u{328}', '\u{172}'),
    ('\u{55}', '\u{32d}', '\u{1e76}'),
    ('\u{55}', '\u{330}', '\u{1e74}'),
    ('\u{56}', '\u{303}', '\u{1e7c}'),
    ('\u{56}', '\u{323}', '\u{1e7e}'),
    ('\u{57}', '\u{300}', '\u{1e80}'),
    ('\u{57}', '\u{301}', '\u{1e82}'),
    ('\u{57}', '\u{302}', '\u{174}'),
    ('\u{57}', '\u{307}', '\u{1e86}'),
    ('\u{57}', '\u{308}', '\u{1e84}'),
    ('\u{57}', '\u{323}', '\u{1e88}'),
    ('\u{58}', '\u{307}', '\u{1e8a}'),
    ('\u{58}', '\u{308}', '\u{1e8c}'),
    ('\u{59}', '\u{300}', '\u{1ef2}'),
    ('\u{59}', '\u{301}', '\u{dd}'),
    ('\u{59}', '\u{302}', '\u{176}'),
    ('\u{59}', '\u{303}', '\u{1ef8}'),
    ('\u{59}', '\u{304}', '\u{232}'),
    ('\u{59}', '\u{307}', '\u{1e8e}'),
    ('\u{59}', '\u{308}', '\u{178}'),
    ('\u{59}', '\u{309}', '\u{1ef6}'),
    ('\u{59}', '\u{323}', '\u{1ef4}'),
    ('\u{5a}', '\u{301}', '\u{179}'),
    ('\u{5a}', '\u{302}', '\u{1e90}'),
    ('\u{5a}', '\u{307}', '\u{17b}'),
    ('\u{5a}', '\u{30c}', '\u{17d}'),
    ('\u{5a}', '\u{323}', '\u{1e92}'),
    ('\u{5a}', '\u{331}', '\u{1e94}'),
    ('\u{61}', '\u{300}', '\u{e0}'),
    ('\u{61}', '\u{301}', '\u{e1}'),
    ('\u{61}', '\u{302}', '\u{e2}'),
    ('\u{61}', '\u{303}', '\u{e3}'),
    ('\u{61}', '\u{304}', '\u{101}'),
    ('\u{61}', '\u{306}', '\u{103}'),
    ('\u{61}', '\u{307}', '\u{227}'),
    ('\u{61}', '\u{308}', '\u{e4}'),
    ('\u{61}', '\u{309}', '\u{1ea3}'),
    ('\u{61}', '\u{30a}', '\u{e5}'),
    ('\u{61}', '\u{30c}', '\u{1ce}'),
    ('\u{61}', '\u{30f}', '\u{201}'),
    ('\u{61}', '\u{311}', '\u{203}'),
    ('\u{61}', '\u{323}', '\u{1ea1}'),
    ('\u{61}', '\u{325}', '\u{1e01}'),
    ('\u{61}', '\u{328}', '\u{105}'),
    ('\u{62}', '\u{307}', '\u{1e03}'),
    ('\u{62}', '\u{323}', '\u{1e05}'),
    ('\u{62}', '\u{331}', '\u{1e07}'),
    ('\u{63}', '\u{301}', '\u{107}'),
    ('\u{63}', '\u{302}', '\u{109}'),
    ('\u{63}', '\u{307}', '\u{10b}'),
    ('\u{63}', '\u{30c}', '\u{10d}'),
    ('\u{63}', '\u{327}', '\u{e7}'),
    ('\u{64}', '\u{307}', '\u{1e0b}'),
    ('\u{64}', '\u{30c}', '\u{10f}'),
    ('\u{64}', '\u{323}', '\u{1e0d}'),
    ('\u{64}', '\u{327}', '\u{1e11}'),
    ('\u{64}', '\u{32d}', '\u{1e13}'),
    ('\u{64}', '\u{331}', '\u{1e0f}'),
    ('\u{65}', '\u{300}', '\u{e8}'),
    ('\u{65}', '\u{301}', '\u{e9}'),
    ('\u{65}', '\u{302}', '\u{ea}'),
    ('\u{65}', '\u{303}', '\u{1ebd}'),
    ('\u{65}', '\u{304}', '\u{113}'),
    ('\u{65}', '\u{306}', '\u{115}'),
    ('\u{65}', '\u{307}', '\u{117}'),
    ('\u{65}', '\u{308}', '\u{eb}'),
    ('\u{65}', '\u{309}', '\u{1ebb}'),
    ('\u{65}', '\u{30c}', '\u{11b}'),
    ('\u{65}', '\u{30f}', '\u{205}'),
    ('\u{65}', '\u{311}', '\u{207}'),
    ('\u{65}', '\u{323}', '\u{1eb9}'),
    ('\u{65}', '\u{327}', '\u{229}'),
    ('\u{65}', '\u{328}', '\u{119}'),
    ('\u{65}', '\u{32d}', '\u{1e19}'),
    ('\u{65}', '\u{330}', '\u{1e1b}'),
    ('\u{66}', '\u{307}', '\u{1e1f}'),
    ('\u{67}', '\u{301}', '\u{1f5}'),
    ('\u{67}', '\u{302}', '\u{11d}'),
    ('\u{67}', '\u{304}', '\u{1e21}'),
    ('\u{67}', '\u{306}', '\u{11f}'),
    ('\u{67}', '\u{307}', '\u{121}'),
    ('\u{67}', '\u{30c}', '\u{1e7}'),
    ('\u{67}', '\u{327}', '\u{123}'),
    ('\u{68}', '\u{302}', '\u{125}'),
    ('\u{68}', '\u{307}', '\u{1e23}'),
    ('\u{68}', '\u{308}', '\u{1e27}'),
    ('\u{68}', '\u{30c}', '\u{21f}'),
    ('\u{68}', '\u{323}', '\u{1e25}'),
    ('\u{68}', '\u{327}', '\u{1e29}'),
    ('\u{68}', '\u{32e}', '\u{1e2b}'),
    ('\u{68}', '\u{331}', '\u{1e96}'),
    ('\u{69}', '\u{300}', '\u{ec}'),
    ('\u{69}', '\u{301}', '\u{ed}'),
    ('\u{69}', '\u{302}', '\u{ee}'),
    ('\u{69}', '\u{303}', '\u{129}'),
    ('\u{69}', '\u{304}', '\u{12b}'),
    ('\u{69}', '\u{306}', '\u{12d}'),
    ('\u{69}', '\u{308}', '\u{ef}'),
    ('\u{69}', '\u{309}', '\u{1ec9}'),
    ('\u{69}', '\u{30c}', '\u{1d0}'),
    ('\u{69}', '\u{30f}', '\u{209}'),
    ('\u{69}', '\u{311}', '\u{20b}'),
    ('\u{69}', '\u{323}', '\u{1ecb}'),
    ('\u{69}', '\u{328}', '\u{12f}'),
    ('\u{69}', '\u{330}', '\u{1e2d}'),
    ('\u{6a}', '\u{302}', '\u{135}'),
    ('\u{6a}', '\u{30c}', '\u{1f0}'),
    ('\u{6b}', '\u{301}', '\u{1e31}'),
    ('\u{6b}', '\u{30c}', '\u{1e9}'),
    ('\u{6b}', '\u{323}', '\u{1e33}'),
    ('\u{6b}', '\u{327}', '\u{137}'),
    ('\u{6b}', '\u{331}', '\u{1e35}'),
    ('\u{6c}', '\u{301}', '\u{13a}'),
    ('\u{6c}', '\u{30c}', '\u{13e}'),
    ('\u{6c}', '\u{323}', '\u{1e37}'),
    ('\u{6c}', '\u{327}', '\u{13c}'),
    ('\u{6c}', '\u{32d}', '\u{1e3d}'),
    ('\u{6c}', '\u{331}', '\u{1e3b}'),
    ('\u{6d}', '\u{301}', '\u{1e3f}'),
    ('\u{6d}', '\u{307}', '\u{1e41}'),
    ('\u{6d}', '\u{323}', '\u{1e43}'),
    ('\u{6e}', '\u{300}', '\u{1f9}'),
    ('\u{6e}', '\u{301}', '\u{144}'),
    ('\u{6e}', '\u{303}', '\u{f1}'),
    ('\u{6e}', '\u{307}', '\u{1e45}'),
    ('\u{6e}', '\u{30c}', '\u{148}'),
    ('\u{6e}', '\u{323}', '\u{1e47}'),
    ('\u{6e}', '\u{327}', '\u{146}'),
    ('\u{6e}', '\u{32d}', '\u{1e4b}'),
    ('\u{6e}', '\u{331}', '\u{1e49}'),
    ('\u{6f}', '\u{300}', '\u{f2}'),
    ('\u{6f}', '\u{301}', '\u{f3}'),
    ('\u{6f}', '\u{302}', '\u{f4}'),
    ('\u{6f}', '\u{303}', '\u{f5}'),
    ('\u{6f}', '\u{304}', '\u{14d}'),
    ('\u{6f}', '\u{306}', '\u{14f}'),
    ('\u{6f}', '\u{307}', '\u{22f}'),
    ('\u{6f}', '\u{308}', '\u{f6}'),
    ('\u{6f}', '\u{309}', '\u{1ecf}'),
    ('\u{6f}', '\u{30b}', '\u{151}'),
    ('\u{6f}', '\u{30c}', '\u{1d2}'),
    ('\u{6f}', '\u{30f}', '\u{20d}'),
    ('\u{6f}', '\u{311}', '\u{20f}'),
    ('\u{6f}', '\u{31b}', '\u{1a1}'),
    ('\u{6f}', '\u{323}', '\u{1ecd}'),
    ('\u{6f}', '\u{328}', '\u{1eb}'),
    ('\u{70}', '\u{301}', '\u{1e55}'),
    ('\u{70}', '\u{307}', '\u{1e57}'),
    ('\u{72}', '\u{301}', '\u{155}'),
    ('\u{72}', '\u{307}', '\u{1e59}'),
    ('\u{72}', '\u{30c}', '\u{159}'),
    ('\u{72}', '\u{30f}', '\u{211}'),
    ('\u{72}', '\u{311}', '\u{213}'),
    ('\u{72}', '\u{323}', '\u{1e5b}'),
    ('\u{72}', '\u{327}', '\u{157}'),
    ('\u{72}', '\u{331}', '\u{1e5f}'),
    ('\u{73}', '\u{301}', '\u{15b}'),
    ('\u{73}', '\u{302}', '\u{15d}'),
    ('\u{73}', '\u{307}', '\u{1e61}'),
    ('\u{73}', '\u{30c}', '\u{161}'),
    ('\u{73}', '\u{323}', '\u{1e63}'),
    ('\u{73}', '\u{326}', '\u{219}'),
    ('\u{73}', '\u{327}', '\u{15f}'),
    ('\u{74}', '\u{307}', '\u{1e6b}'),
    ('\u{74}', '\u{308}', '\u{1e97}'),
    ('\u{74}', '\u{30c}', '\u{165}'),
    ('\u{74}', '\u{323}', '\u{1e6d}'),
    ('\u{74}', '\u{326}', '\u{21b}'),
    ('\u{74}', '\u{327}', '\u{163}'),
    ('\u{74}', '\u{32d}', '\u{1e71}'),
    ('\u{74}', '\u{331}', '\u{1e6f}'),
    ('\u{75}', '\u{300}', '\u{f9}'),
    ('\u{75}', '\u{301}', '\u{fa}'),
    ('\u{75}', '\u{302}', '\u{fb}'),
    ('\u{75}', '\u{303}', '\u{169}'),
    ('\u{75}', '\u{304}', '\u{16b}'),
    ('\u{75}', '\u{306}', '\u{16d}'),
    ('\u{75}', '\u{308}', '\u{fc}'),
    ('\u{75}', '\u{309}', '\u{1ee7}'),
    ('\u{75}', '\u{30a}', '\u{16f}'),
    ('\u{75}', '\u{30b}', '\u{171}'),
    ('\u{75}', '\u{30c}', '\u{1d4}'),
    ('\u{75}', '\u{30f}', '\u{215}'),
    ('\u{75}', '\u{311}', '\u{217}'),
    ('\u{75}', '\u{31b}', '\u{1b0}'),
    ('\u{75}', '\u{323}', '\u{1ee5}'),
    ('\u{75}', '\u{324}', '\u{1e73}'),
    ('\u{75}', '\u{328}', '\u{173}'),
    ('\u{75}', '\u{32d}', '\u{1e77}'),
    ('\u{75}', '\u{330}', '\u{1e75}'),
    ('\u{76}', '\u{303}', '\u{1e7d}'),
    ('\u{76}', '\u{323}', '\u{1e7f}'),
    ('\u{77}', '\u{300}', '\u{1e81}'),
    ('\u{77}', '\u{301}', '\u{1e83}'),
    ('\u{77}', '\u{302}', '\u{175}'),
    ('\u{77}', '\u{307}', '\u{1e87}'),
    ('\u{77}', '\u{308}', '\u{1e85}'),
    ('\u{77}', '\u{30a}', '\u{1e98}'),
    ('\u{77}', '\u{323}', '\u{1e89}'),
    ('\u{78}', '\u{307}', '\u{1e8b}'),
    ('\u{78}', '\u{308}', '\u{1e8d}'),
    ('\u{79}', '\u{300}', '\u{1ef3}'),
    ('\u{79}', '\u{301}', '\u{fd}'),
    ('\u{79}', '\u{302}', '\u{177}'),
    ('\u{79}', '\u{303}', '\u{1ef9}'),
    ('\u{79}', '\u{304}', '\u{233}'),
    ('\u{79}', '\u{307}', '\u{1e8f}'),
    ('\u{79}', '\u{308}', '\u{ff}'),
    ('\u{79}', '\u{309}', '\u{1ef7}'),
    ('\u{79}', '\u{30a}', '\u{1e99}'),
    ('\u{79}', '\u{323}', '\u{1ef5}'),
    ('\u{7a}', '\u{301}', '\u{17a}'),
    ('\u{7a}', '\u{302}', '\u{1e91}'),
    ('\u{7a}', '\u{307}', '\u{17c}'),
    ('\u{7a}', '\u{30c}', '\u{17e}'),
    ('\u{7a}', '\u{323}', '\u{1e93}'),
    ('\u{7a}', '\u{331}', '\u{1e95}'),
    ('\u{c2}', '\u{300}', '\u{1ea6}'),
    ('\u{c2}', '\u{301}', '\u{1ea4}'),
    ('\u{c2}', '\u{303}', '\u{1eaa}'),
    ('\u{c2}', '\u{309}', '\u{1ea8}'),
    ('\u{c4}', '\u{304}', '\u{1de}'),
    ('\u{c5}', '\u{301}', '\u{1fa}'),
    ('\u{c6}', '\u{301}', '\u{1fc}'),
    ('\u{c6}', '\u{304}', '\u{1e2}'),
    ('\u{c7}', '\u{301}', '\u{1e08}'),
    ('\u{ca}', '\u{300}', '\u{1ec0}'),
    ('\u{ca}', '\u{301}', '\u{1ebe}'),
    ('\u{ca}', '\u{303}', '\u{1ec4}'),
    ('\u{ca}', '\u{309}', '\u{1ec2}'),
    ('\u{cf}', '\u{301}', '\u{1e2e}'),
    ('\u{d4}', '\u{300}', '\u{1ed2}'),
    ('\u{d4}', '\u{301}', '\u{1ed0}'),
    ('\u{d4}', '\u{303}', '\u{1ed6}'),
    ('\u{d4}', '\u{309}', '\u{1ed4}'),
    ('\u{d5}', '\u{301}', '\u{1e4c}'),
    ('\u{d5}', '\u{304}', '\u{22c}'),
    ('\u{d5}', '\u{308}', '\u{1e4e}'),
    ('\u{d6}', '\u{304}', '\u{22a}'),
    ('\u{d8}', '\u{301}', '\u{1fe}'),
    ('\u{dc}', '\u{300}', '\u{1db}'),
    ('\u{dc}', '\u{301}', '\u{1d7}'),
    ('\u{dc}', '\u{304}', '\u{1d5}'),
    ('\u{dc}', '\u{30c}', '\u{1d9}'),
    ('\u{e2}', '\u{300}', '\u{1ea7}'),
    ('\u{e2}', '\u{301}', '\u{1ea5}'),
    ('\u{e2}', '\u{303}', '\u{1eab}'),
    ('\u{e2}', '\u{309}', '\u{1ea9}'),
    ('\u{e4}', '\u{304}', '\u{1df}'),
    ('\u{e5}', '\u{301}', '\u{1fb}'),
    ('\u{e6}', '\u{301}', '\u{1fd}'),
    ('\u{e6}', '\u{304}', '\u{1e3}'),
    ('\u{e7}', '\u{301}', '\u{1e09}'),
    ('\u{ea}', '\u{300}', '\u{1ec1}'),
    ('\u{ea}', '\u{301}', '\u{1ebf}'),
    ('\u{ea}', '\u{303}', '\u{1ec5}'),
    ('\u{ea}', '\u{309}', '\u{1ec3}'),
    ('\u{ef}', '\u{301}', '\u{1e2f}'),
    ('\u{f4}', '\u{300}', '\u{1ed3}'),
    ('\u{f4}', '\u{301}', '\u{1ed1}'),
    ('\u{f4}', '\u{303}', '\u{1ed7}'),
    ('\u{f4}', '\u{309}', '\u{1ed5}'),
    ('\u{f5}', '\u{301}', '\u{1e4d}'),
    ('\u{f5}', '\u{304}', '\u{22d}'),
    ('\u{f5}', '\u{308}', '\u{1e4f}'),
    ('\u{f6}', '\u{304}', '\u{22b}'),
    ('\u{f8}', '\u{301}', '\u{1ff}'),
    ('\u{fc}', '\u{300}', '\u{1dc}'),
    ('\u{fc}', '\u{301}', '\u{1d8}'),
    ('\u{fc}', '\u{304}', '\u{1d6}'),
    ('\u{fc}', '\u{30c}', '\u{1da}'),
    ('\u{102}', '\u{300}', '\u{1eb0}'),
    ('\u{102}', '\u{301}', '\u{1eae}'),
    ('\u{102}', '\u{303}', '\u{1eb4}'),
    ('\u{102}', '\u{309}', '\u{1eb2}'),
    ('\u{103}', '\u{300}', '\u{1eb1}'),
    ('\u{103}', '\u{301}', '\u{1eaf}'),
    ('\u{103}', '\u{303}', '\u{1eb5}'),
    ('\u{103}', '\u{309}', '\u{1eb3}'),
    ('\u{112}', '\u{300}', '\u{1e14}'),
    ('\u{112}', '\u{301}', '\u{1e16}'),
    ('\u{113}', '\u{300}', '\u{1e15}'),
    ('\u{113}', '\u{301}', '\u{1e17}'),
    ('\u{14c}', '\u{300}', '\u{1e50}'),
    ('\u{14c}', '\u{301}', '\u{1e52}'),
    ('\u{14d}', '\u{300}', '\u{1e51}'),
    ('\u{14d}', '\u{301}', '\u{1e53}'),
    ('\u{15a}', '\u{307}', '\u{1e64}'),
    ('\u{15b}', '\u{307}', '\u{1e65}'),
    ('\u{160}', '\u{307}', '\u{1e66}'),
    ('\u{161}', '\u{307}', '\u{1e67}'),
    ('\u{168}', '\u{301}', '\u{1e78}'),
    ('\u{169}', '\u{301}', '\u{1e79}'),
    ('\u{16a}', '\u{308}', '\u{1e7a}'),
    ('\u{16b}', '\u{308}', '\u{1e7b}'),
    ('\u{17f}', '\u{307}', '\u{1e9b}'),
    ('\u{1a0}', '\u{300}', '\u{1edc}'),
    ('\u{1a0}', '\u{301}', '\u{1eda}'),
    ('\u{1a0}', '\u{303}', '\u{1ee0}'),
    ('\u{1a0}', '\u{309}', '\u{1ede}'),
    ('\u{1a0}', '\u{323}', '\u{1ee2}'),
    ('\u{1a1}', '\u{300}', '\u{1edd}'),
    ('\u{1a1}', '\u{301}', '\u{1edb}'),
    ('\u{1a1}', '\u{303}', '\u{1ee1}'),
    ('\u{1a1}', '\u{309}', '\u{1edf}'),
    ('\u{1a1}', '\u{323}', '\u{1ee3}'),
    ('\u{1af}', '\u{300}', '\u{1eea}'),
    ('\u{1af}', '\u{301}', '\u{1ee8}'),
    ('\u{1af}', '\u{303}', '\u{1eee}'),
    ('\u{1af}', '\u{309}', '\u{1eec}'),
    ('\u{1af}', '\u{323}', '\u{1ef0}'),
    ('\u{1b0}', '\u{300}', '\u{1eeb}'),
    ('\u{1b0}', '\u{301}', '\u{1ee9}'),
    ('\u{1b0}', '\u{303}', '\u{1eef}'),
    ('\u{1b0}', '\u{309}', '\u{1eed}'),
    ('\u{1b0}', '\u{323}', '\u{1ef1}'),
    ('\u{1b7}', '\u{30c}', '\u{1ee}'),
    ('\u{1ea}', '\u{304}', '\u{1ec}'),
    ('\u{1eb}', '\u{304}', '\u{1ed}'),
    ('\u{226}', '\u{304}', '\u{1e0}'),
    ('\u{227}', '\u{304}', '\u{1e1}'),
    ('\u{228}', '\u{306}', '\u{1e1c}'),
    ('\u{229}', '\u{306}', '\u{1e1d}'),
    ('\u{22e}', '\u{304}', '\u{230}'),
    ('\u{22f}', '\u{304}', '\u{231}'),
    ('\u{292}', '\u{30c}', '\u{1ef}'),
    ('\u{1e36}', '\u{304}', '\u{1e38}'),
    ('\u{1e37}', '\u{304}', '\u{1e39}'),
    ('\u{1e5a}', '\u{304}', '\u{1e5c}'),
    ('\u{1e5b}', '\u{304}', '\u{1e5d}'),
    ('\u{1e62}', '\u{307}', '\u{1e68}'),
    ('\u{1e63}', '\u{307}', '\u{1e69}'),
    ('\u{1ea0}', '\u{302}', '\u{1eac}'),
    ('\u{1ea0}', '\u{306}', '\u{1eb6}'),
    ('\u{1ea1}', '\u{302}', '\u{1ead}'),
    ('\u{1ea1}', '\u{306}', '\u{1eb7}'),
    ('\u{1eb8}', '\u{302}', '\u{1ec6}'),
    ('\u{1eb9}', '\u{302}', '\u{1ec7}'),
    ('\u{1ecc}', '\u{302}', '\u{1ed8}'),
    ('\u{1ecd}', '\u{302}', '\u{1ed9}'),
];

/// Canonical composition of Latin base + combining mark pairs, repeated (so `e` + U+0302 +
/// U+0301 composes in two steps).
pub fn nfc_latin(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last: Option<char> = None;
    for c in s.chars() {
        if let Some(prev) = last
            && let Ok(i) = COMPOSE.binary_search_by(|&(a, b, _)| (a, b).cmp(&(prev, c)))
        {
            last = Some(COMPOSE[i].2);
            continue;
        }
        if let Some(prev) = last.replace(c) {
            out.extend([prev]);
        }
    }
    out.extend(last);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // REF crypto.test.ts: checked-in ciphertexts. If one stops decrypting, users are locked out.
    const V1_FIXTURE: &str = "ZDFmMGRiZjlhOTRhYzJhZDVjODU0YTY4Y2E4MmI2M2M6YTg2MWMwZDA1ZTA0YTNhYTkyMDgzMmYxOjdlYTM5YzcxOGFjNjY3ODc1YjVjMWVmZTBmYWEzMzUzY2Q1NGFkYTczMDVmM2RkOGQ1MTllMDM3ZjFkYWY3YTE5YTQ2NDE2NTRiYmI=";
    const V1_PLAIN: &str = "v1 plain — ünïcode";
    const NFC_PASS: &str = "café rösti";
    const NFD_PASS: &str = "cafe\u{301} ro\u{308}sti";
    const V1_NFD_FIXTURE: &str = "MzdhYzE1YmJiZjVjZDMxZGJiOGMzMzRiZWY3OWU5YTQ6YWNlZTlhMjI2OTExYWNiOGM2MTA5MTM5OjBkMTdhZjBjMGZiM2VmMGQ2YjlmNDM5MWM1N2ZlMzQ4MDA2Yjk4NTkyYjA3ZDQ5YTg1OGMxNjU5Nzg2MjgyMDU1MzZjZGNiZmYyNjZkNjRhNTlmYjkwOWQ2YzBlYzQ3Yjg5Y2Q=";
    const KH2_FIXTURE: &str = "a2gyOnBia2RmMi1zaGEyNTY6MTAwMDAwOmM4NDViNjFjNTEwMjYzMTJjMzcwMTMyNTM3M2I4NzQ5OjA1MDNmNTYyNjBjZDkwY2E5ZWFjMTU3YTpmMTQzOGMzMjM5NDQ4NDIzMWExNjYzODUyZmU5ODRiNWU2Nzk1M2NiZWI0MTgxNDMwYjgzMmI0OWFmNWRhYmEyMGM3Mjg1ZjdmMmFhMzA=";
    const KH2_PLAIN: &str = "kh2 plain — ünïcode";

    fn kh2_with(iterations: &str, kdf: &str) -> String {
        let text = atob(KH2_FIXTURE).unwrap();
        let rest: Vec<&str> = text.split(':').skip(3).collect();
        STANDARD.encode(format!("kh2:{kdf}:{iterations}:{}", rest.join(":")))
    }

    #[test]
    fn nfd_pass_composes_to_the_nfc_one() {
        assert_ne!(NFD_PASS, NFC_PASS);
        assert_eq!(nfc_latin(NFD_PASS), NFC_PASS);
        assert_eq!(nfc_latin("e\u{302}\u{301}x"), "\u{1ebf}x");
        assert_eq!(nfc_latin(""), "");
        assert_eq!(nfc_latin("\u{301}a"), "\u{301}a");
    }

    #[test]
    fn opens_a_checked_in_file_in_the_original_format() {
        assert_eq!(decrypt(V1_FIXTURE, "hunter2").unwrap(), V1_PLAIN);
    }

    #[test]
    fn opens_the_original_format_without_the_base64_wrapper() {
        assert_eq!(
            decrypt(&atob(V1_FIXTURE).unwrap(), "hunter2").unwrap(),
            V1_PLAIN
        );
    }

    #[test]
    fn opens_a_kh2_file_from_nfc_or_nfd_passphrase() {
        assert_eq!(decrypt(KH2_FIXTURE, NFC_PASS).unwrap(), KH2_PLAIN);
        assert_eq!(decrypt(KH2_FIXTURE, NFD_PASS).unwrap(), KH2_PLAIN);
    }

    #[test]
    fn still_opens_an_old_file_written_from_a_decomposed_keyboard() {
        assert_eq!(
            decrypt(V1_NFD_FIXTURE, NFD_PASS).unwrap(),
            "written from a decomposed keyboard"
        );
    }

    #[test]
    fn rejects_a_wrong_passphrase_on_both_formats() {
        assert_eq!(decrypt(V1_FIXTURE, "nope"), Err(EncError::Wrong));
        assert_eq!(decrypt(KH2_FIXTURE, "nope"), Err(EncError::Wrong));
    }

    #[test]
    fn rejects_bad_iteration_counts_before_the_kdf() {
        for it in [
            "10",
            "99999",
            "5000001",
            "1000000000",
            "-600000",
            "6e5",
            "0x927c0",
            "",
        ] {
            match decrypt(&kh2_with(it, KH2_KDF), NFC_PASS) {
                Err(EncError::Format(m)) => {
                    assert!(m.to_lowercase().contains("iteration"), "{it}: {m}")
                }
                other => panic!("{it}: {other:?}"),
            }
        }
    }

    #[test]
    fn rejects_an_unknown_kdf() {
        match decrypt(&kh2_with("100000", "argon2id"), NFC_PASS) {
            Err(EncError::Format(m)) => assert!(m.to_lowercase().contains("kdf")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn rejects_malformed_kh2_salt_iv_or_ciphertext() {
        let text = atob(KH2_FIXTURE).unwrap();
        let p: Vec<&str> = text.split(':').collect();
        let bad = |s: &str, i: &str, c: &str| {
            STANDARD.encode(format!("kh2:{}:{}:{s}:{i}:{c}", p[1], p[2]))
        };
        assert!(decrypt(&bad("zz", p[4], p[5]), NFC_PASS).is_err());
        assert!(decrypt(&bad(p[3], "00", p[5]), NFC_PASS).is_err());
        assert!(decrypt(&bad(p[3], p[4], ""), NFC_PASS).is_err());
        assert!(decrypt(&format!("{text}:extra"), NFC_PASS).is_err());
    }

    #[test]
    fn encrypt_writes_base64_of_lowercase_hex_and_round_trips() {
        let body = encrypt_with("hi ü", "pw", [0xab; 16], [0x01; 12]);
        let raw = atob(&body).unwrap();
        let p: Vec<&str> = raw.split(':').collect();
        assert_eq!(p[0], "ab".repeat(16));
        assert_eq!(p[1], "01".repeat(12));
        assert_eq!(p[2].len(), 2 * (5 + 16));
        assert_eq!(decrypt(&body, "pw").unwrap(), "hi ü");
        assert_ne!(encrypt("x", "pw"), encrypt("x", "pw"));
    }

    #[test]
    fn rejects_input_that_is_not_an_envelope() {
        assert!(matches!(decrypt("", "pw"), Err(EncError::Format(_))));
        assert!(matches!(decrypt("%%%", "pw"), Err(EncError::Format(_))));
        assert!(matches!(decrypt("a:b", "pw"), Err(EncError::Format(_))));
    }
}
