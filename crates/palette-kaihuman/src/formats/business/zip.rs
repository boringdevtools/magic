//! A minimal store-only (uncompressed) zip writer (REF console `lib/business/zip.ts`);
//! receipts and PDFs are compressed already. CRC-32 comes from `crc32fast`.
//!
//! Owner: kh D2. `modified` is a local civil date-time (zip tools expect local time).

use jiff::civil::DateTime;

pub const TOO_LARGE: &str = "Zip too large.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    pub path: String,
    pub bytes: Vec<u8>,
    pub modified: Option<DateTime>,
}

const MAX_ENTRIES: usize = 0xffff;
const MAX_BYTES: u64 = 0xffff_ffff;
const LOCAL_HEADER: usize = 30;
const CENTRAL_HEADER: usize = 46;
const END_RECORD: usize = 22;
/// Bit 11: names are UTF-8, so `Beleg-ä.pdf` reads back as written.
const UTF8_FLAG: u16 = 0x0800;
const VERSION: u16 = 20;

pub fn crc32(bytes: &[u8]) -> u32 {
    crc32fast::hash(bytes)
}

/// MS-DOS `(date, time)`; before 1980 or without a date it is 1980-01-01 00:00.
fn dos_date_time(d: Option<DateTime>) -> (u16, u16) {
    match d {
        Some(d) if d.year() >= 1980 => (
            (((d.year() - 1980) as u16) << 9) | ((d.month() as u16) << 5) | d.day() as u16,
            ((d.hour() as u16) << 11) | ((d.minute() as u16) << 5) | (d.second() as u16 >> 1),
        ),
        _ => ((1 << 5) | 1, 0),
    }
}

/// The size limits, on lengths alone (no bytes touched): `(name length, content length)` per entry.
pub fn check_size(entries: &[(usize, usize)]) -> Result<(), String> {
    if entries.len() > MAX_ENTRIES {
        return Err(TOO_LARGE.into());
    }
    let total = entries.iter().fold(END_RECORD as u64, |t, (name, len)| {
        t + (LOCAL_HEADER + CENTRAL_HEADER + 2 * name) as u64 + *len as u64
    });
    if total > MAX_BYTES {
        return Err(TOO_LARGE.into());
    }
    Ok(())
}

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// Store-only zip without ZIP64: `Err("Zip too large.")` past 65535 entries or 4 GiB.
pub fn zip_store(entries: &[ZipEntry]) -> Result<Vec<u8>, String> {
    let lens: Vec<(usize, usize)> = entries
        .iter()
        .map(|e| (e.path.len(), e.bytes.len()))
        .collect();
    check_size(&lens)?;
    let mut out = Vec::new();
    // (offset, crc, date, time)
    let mut central = Vec::with_capacity(entries.len());
    for e in entries {
        let name = e.path.as_bytes();
        let crc = crc32(&e.bytes);
        let (date, time) = dos_date_time(e.modified);
        central.push((out.len() as u32, crc, date, time));
        put32(&mut out, 0x0403_4b50);
        put16(&mut out, VERSION);
        put16(&mut out, UTF8_FLAG);
        put16(&mut out, 0);
        put16(&mut out, time);
        put16(&mut out, date);
        put32(&mut out, crc);
        put32(&mut out, e.bytes.len() as u32);
        put32(&mut out, e.bytes.len() as u32);
        put16(&mut out, name.len() as u16);
        put16(&mut out, 0);
        out.extend_from_slice(name);
        out.extend_from_slice(&e.bytes);
    }
    let cd_start = out.len();
    for (e, (offset, crc, date, time)) in entries.iter().zip(central) {
        let name = e.path.as_bytes();
        put32(&mut out, 0x0201_4b50);
        put16(&mut out, VERSION);
        put16(&mut out, VERSION);
        put16(&mut out, UTF8_FLAG);
        put16(&mut out, 0);
        put16(&mut out, time);
        put16(&mut out, date);
        put32(&mut out, crc);
        put32(&mut out, e.bytes.len() as u32);
        put32(&mut out, e.bytes.len() as u32);
        put16(&mut out, name.len() as u16);
        // Extra field, comment, disk number, internal and external attributes stay zero.
        out.extend_from_slice(&[0; 12]);
        put32(&mut out, offset);
        out.extend_from_slice(name);
    }
    let cd_size = out.len() - cd_start;
    put32(&mut out, 0x0605_4b50);
    put32(&mut out, 0);
    put16(&mut out, entries.len() as u16);
    put16(&mut out, entries.len() as u16);
    put32(&mut out, cd_size as u32);
    put32(&mut out, cd_start as u32);
    put16(&mut out, 0);
    Ok(out)
}

/// Test helper: reads a stored zip back from its central directory, like unzip tools.
#[cfg(test)]
pub(crate) fn unzip_stored(zip: &[u8]) -> Vec<(String, Vec<u8>)> {
    let u16_at = |at: usize| u16::from_le_bytes([zip[at], zip[at + 1]]) as usize;
    let u32_at = |at: usize| u16_at(at) | (u16_at(at + 2) << 16);
    let eocd = zip.len() - 22;
    assert_eq!(u32_at(eocd), 0x0605_4b50);
    let count = u16_at(eocd + 10);
    let mut at = u32_at(eocd + 16);
    assert_eq!(at + u32_at(eocd + 12), eocd);
    let mut out = Vec::new();
    for _ in 0..count {
        assert_eq!(u32_at(at), 0x0201_4b50);
        let name_len = u16_at(at + 28);
        let local = u32_at(at + 42);
        let name = String::from_utf8(zip[at + 46..at + 46 + name_len].to_vec()).unwrap();
        assert_eq!(u32_at(local), 0x0403_4b50);
        assert_eq!(u16_at(local + 6), u16_at(at + 8));
        assert_eq!(u32_at(local + 14), u32_at(at + 16));
        let local_name_len = u16_at(local + 26);
        assert_eq!(
            &zip[local + 30..local + 30 + local_name_len],
            name.as_bytes()
        );
        let size = u32_at(at + 24);
        let start = local + 30 + local_name_len + u16_at(local + 28);
        out.push((name, zip[start..start + size].to_vec()));
        at += 46 + name_len + u16_at(at + 30) + u16_at(at + 32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Header fields of entry `i`, from the central directory.
    fn central_fields(zip: &[u8], i: usize) -> (u16, u16, u16, u16, u32) {
        let u16_at = |at: usize| u16::from_le_bytes([zip[at], zip[at + 1]]);
        let u32_at = |at: usize| u32::from(u16_at(at)) | (u32::from(u16_at(at + 2)) << 16);
        let eocd = zip.len() - 22;
        let mut at = u32_at(eocd + 16) as usize;
        for _ in 0..i {
            at += 46 + u16_at(at + 28) as usize;
        }
        (
            u16_at(at + 8),
            u16_at(at + 10),
            u16_at(at + 12),
            u16_at(at + 14),
            u32_at(at + 16),
        )
    }

    #[test]
    fn writes_stored_entries_with_utf8_names_whose_headers_and_offsets_parse_back() {
        let a = b"hello world".to_vec();
        let b: Vec<u8> = (0..70_000u32).map(|i| ((i * 31) % 256) as u8).collect();
        let zip = zip_store(&[
            ZipEntry {
                path: "summary/README.txt".into(),
                bytes: a.clone(),
                modified: Some(jiff::civil::date(2026, 11, 2).at(13, 45, 30, 0)),
            },
            ZipEntry {
                path: "expenses/2026/Beleg-ä.pdf".into(),
                bytes: b.clone(),
                modified: None,
            },
        ])
        .unwrap();
        let parsed = unzip_stored(&zip);
        assert_eq!(parsed[0], ("summary/README.txt".to_string(), a.clone()));
        assert_eq!(
            parsed[1],
            ("expenses/2026/Beleg-ä.pdf".to_string(), b.clone())
        );
        for (i, bytes) in [a, b].iter().enumerate() {
            let (flags, method, _, _, crc) = central_fields(&zip, i);
            assert_eq!(method, 0);
            assert_eq!(flags & 0x0800, 0x0800);
            assert_eq!(crc, crc32(bytes));
        }
        let (_, _, time, date, _) = central_fields(&zip, 0);
        assert_eq!(date, ((2026 - 1980) << 9) | (11 << 5) | 2);
        assert_eq!(time, (13 << 11) | (45 << 5) | 15);
        // No date given: 1980-01-01 00:00.
        let (_, _, time, date, _) = central_fields(&zip, 1);
        assert_eq!((date, time), ((1 << 5) | 1, 0));
    }

    #[test]
    fn computes_the_same_crc32_as_zlib() {
        // Values from Python's zlib.crc32.
        for (s, want) in [
            ("", 0x0000_0000),
            ("a", 0xe8b7_be43),
            ("The quick brown fox jumps over the lazy dog", 0x414f_a339),
            ("ä€😀", 0x1fdd_d877),
        ] {
            assert_eq!(crc32(s.as_bytes()), want, "{s}");
        }
    }

    #[test]
    fn writes_an_empty_archive_as_a_lone_end_record() {
        assert_eq!(zip_store(&[]).unwrap().len(), 22);
    }

    #[test]
    fn refuses_more_than_65535_entries() {
        let entries: Vec<ZipEntry> = (0..65536)
            .map(|i| ZipEntry {
                path: format!("f{i}"),
                bytes: vec![],
                modified: None,
            })
            .collect();
        assert_eq!(zip_store(&entries), Err("Zip too large.".to_string()));
        assert!(zip_store(&entries[1..]).is_ok());
    }

    #[test]
    fn refuses_an_archive_over_4_gib_before_touching_any_bytes() {
        // Lengths only: the check never needs the bytes.
        assert_eq!(
            check_size(&[(7, 0x1_0000_0000)]),
            Err("Zip too large.".to_string())
        );
        assert!(check_size(&[(7, 1000)]).is_ok());
    }
}
