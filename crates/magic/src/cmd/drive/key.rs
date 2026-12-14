//! Crypt passwords of a drive (D1): two random 32-byte values as 64 hex chars each, kept in
//! the ee file `drive-<name>` as `password=<hex>` / `password2=<hex>` lines. The plain values
//! are stored (rclone's obscure is reversible, so storing its output gains nothing); `obscure`
//! turns them into what rclone reads from `RCLONE_CONFIG_<R>_PASSWORD*` (D3: env of rclone
//! children only, never argv).
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use zeroize::Zeroizing;

use super::config::NameEncoding;
use crate::cmd::env::{self, EeError};

/// No `Debug`: a key must never reach a log line.
pub struct Key {
    password: Zeroizing<String>,
    password2: Zeroizing<String>,
}

const HEX_LEN: usize = 64;

fn hex_ok(v: &str) -> bool {
    v.len() == HEX_LEN && v.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Key {
    /// Parses the ee file text: both lines in any order, blank lines ignored. Errors never
    /// quote a value.
    pub fn parse(text: &[u8]) -> Result<Key, String> {
        let text = std::str::from_utf8(text).map_err(|_| "key file is not UTF-8".to_string())?;
        let mut password: Option<Zeroizing<String>> = None;
        let mut password2: Option<Zeroizing<String>> = None;
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let n = i + 1;
            let Some((k, v)) = line.split_once('=') else {
                return Err(format!("key file line {n}: expected password=<hex>"));
            };
            let slot = match k.trim() {
                "password" => &mut password,
                "password2" => &mut password2,
                _ => return Err(format!("key file line {n}: unknown entry")),
            };
            if slot.is_some() {
                return Err(format!("key file line {n}: {} given twice", k.trim()));
            }
            let v = v.trim();
            if !hex_ok(v) {
                return Err(format!(
                    "key file line {n}: {} must be {HEX_LEN} hex chars",
                    k.trim()
                ));
            }
            *slot = Some(Zeroizing::new(v.to_string()));
        }
        match (password, password2) {
            (Some(password), Some(password2)) => Ok(Key {
                password,
                password2,
            }),
            (None, _) => Err("key file: missing password line".into()),
            (_, None) => Err("key file: missing password2 line".into()),
        }
    }

    /// The ee file text: `password=<hex>\npassword2=<hex>\n`.
    pub fn to_text(&self) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "password={}\npassword2={}\n",
            *self.password, *self.password2
        ))
    }

    /// Plain crypt `password` (64 hex chars).
    pub fn password(&self) -> &str {
        &self.password
    }

    /// Plain crypt `password2` (salt, 64 hex chars).
    pub fn password2(&self) -> &str {
        &self.password2
    }
}

/// An `rclone.conf` section for recovery without magic (`drive key export`).
///
/// Decision: rclone.conf only accepts obscured passwords, and obscuring needs rclone, so the
/// block stays machine-friendly: the plain values sit in comment lines, `password =` and
/// `password2 =` are left empty and the note says to fill them with `rclone obscure -`
/// output. `remote` is the value magic passes as `RCLONE_CONFIG_<R>_REMOTE` (the drive's
/// `remote`); the synced files are under `<name>-crypt:data`.
pub fn export_section(name: &str, remote: &str, key: &Key, name_encoding: NameEncoding) -> String {
    format!(
        "# magic drive {name}: crypt remote for rclone.conf (`rclone config file` shows where).\n\
         # rclone.conf needs obscured passwords: fill password and password2 with the output of\n\
         # `rclone obscure -` (paste the plain value on its stdin). Files: {name}-crypt:data\n\
         # plain password: {}\n\
         # plain password2: {}\n\
         [{name}-crypt]\n\
         type = crypt\n\
         remote = {remote}\n\
         filename_encryption = standard\n\
         directory_name_encryption = true\n\
         filename_encoding = {}\n\
         password = \n\
         password2 = \n",
        key.password(),
        key.password2(),
        name_encoding.as_str(),
    )
}

/// 64 hex chars from 32 random bytes.
fn random_hex() -> Zeroizing<String> {
    let mut b = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut b[..]).expect("system randomness");
    let mut s = Zeroizing::new(String::with_capacity(HEX_LEN));
    for x in b.iter() {
        s.push(char::from(b"0123456789abcdef"[usize::from(x >> 4)]));
        s.push(char::from(b"0123456789abcdef"[usize::from(x & 15)]));
    }
    s
}

/// A fresh key from the system RNG.
pub fn generate() -> Key {
    Key {
        password: random_hex(),
        password2: random_hex(),
    }
}

/// ee file name of a drive's key.
fn secret_name(drive: &str) -> String {
    format!("drive-{drive}")
}

/// Reads `drive-<name>` from ee; locked key = `Exit::Locked` (3), bad content = exit 1.
pub fn load(drive: &str) -> Result<Key, EeError> {
    let name = secret_name(drive);
    let text = env::read_secret(&name)?;
    Key::parse(&text).map_err(|m| EeError::new(env::Exit::Error, format!("{name}: {m}")))
}

/// Writes `drive-<name>` as a new ee file (refuses an existing one).
pub fn store(drive: &str, key: &Key) -> Result<(), EeError> {
    env::write_secret(&secret_name(drive), key.to_text().as_bytes())
}

/// `rclone obscure -` with `<plain>\n` on stdin; the password never reaches argv.
pub fn obscure(rclone_bin: &Path, plain: &str) -> Result<String> {
    let mut child = Command::new(rclone_bin)
        .args(["obscure", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| format!("cannot run {}", rclone_bin.display()))?;
    {
        let mut stdin = child.stdin.take().context("rclone obscure: no stdin")?;
        let line = Zeroizing::new(format!("{plain}\n"));
        stdin
            .write_all(line.as_bytes())
            .context("rclone obscure: writing stdin")?;
    }
    let out = child.wait_with_output().context("rclone obscure")?;
    if !out.status.success() {
        bail!("rclone obscure failed ({})", out.status);
    }
    let s = String::from_utf8(out.stdout).context("rclone obscure: output is not UTF-8")?;
    let s = s.trim();
    if s.is_empty() {
        bail!("rclone obscure printed nothing");
    }
    Ok(s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    const A: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const B: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    #[test]
    fn parse_table() {
        let ok = [
            format!("password={A}\npassword2={B}\n"),
            format!("password2={B}\npassword={A}"),
            format!("\n  password = {A} \r\n\npassword2={B}\n\n"),
        ];
        for t in &ok {
            let k = Key::parse(t.as_bytes()).unwrap_or_else(|e| panic!("{t:?}: {e}"));
            assert_eq!((k.password(), k.password2()), (A, B));
        }
        let short = &A[..63];
        let bad = [
            (format!("password={A}\n"), "missing password2"),
            (format!("password2={B}\n"), "missing password line"),
            (String::new(), "missing password line"),
            (format!("password={short}\npassword2={B}\n"), "64 hex"),
            (format!("password={A}\npassword2={}g\n", &B[..63]), "64 hex"),
            (format!("password={A}0\npassword2={B}\n"), "64 hex"),
            (format!("password={A}\npassword2={B}\nhello\n"), "line 3"),
            (
                format!("password={A}\npassword2={B}\nsalt={B}\n"),
                "unknown",
            ),
            (
                format!("password={A}\npassword={A}\npassword2={B}\n"),
                "twice",
            ),
        ];
        for (t, want) in &bad {
            let Err(e) = Key::parse(t.as_bytes()) else {
                panic!("{t:?} parsed");
            };
            assert!(e.contains(want), "{t:?}: {e}");
            assert!(!e.contains(&A[..16]) && !e.contains(&B[..16]), "{e}");
        }
        assert!(Key::parse(&[0xff, 0xfe]).is_err());
    }

    #[test]
    fn round_trip() {
        let k = generate();
        assert!(hex_ok(k.password()) && hex_ok(k.password2()));
        assert_ne!(k.password(), k.password2());
        let back = Key::parse(k.to_text().as_bytes()).unwrap();
        assert_eq!(back.password(), k.password());
        assert_eq!(back.password2(), k.password2());
        let fixed = Key::parse(format!("password2={B}\npassword={A}\n").as_bytes()).unwrap();
        assert_eq!(
            fixed.to_text().as_str(),
            format!("password={A}\npassword2={B}\n")
        );
    }

    #[test]
    fn export_golden() {
        let k = Key::parse(format!("password={A}\npassword2={B}\n").as_bytes()).unwrap();
        let want = format!(
            "# magic drive docs: crypt remote for rclone.conf (`rclone config file` shows where).\n\
             # rclone.conf needs obscured passwords: fill password and password2 with the output of\n\
             # `rclone obscure -` (paste the plain value on its stdin). Files: docs-crypt:data\n\
             # plain password: {A}\n\
             # plain password2: {B}\n\
             [docs-crypt]\n\
             type = crypt\n\
             remote = box:drive/docs\n\
             filename_encryption = standard\n\
             directory_name_encryption = true\n\
             filename_encoding = base32\n\
             password = \n\
             password2 = \n"
        );
        assert_eq!(
            export_section("docs", "box:drive/docs", &k, NameEncoding::Base32),
            want
        );
        assert!(
            export_section("docs", "box:d", &k, NameEncoding::Base64)
                .contains("\nfilename_encoding = base64\n")
        );
    }

    fn fake(dir: &Path, body: &str) -> std::path::PathBuf {
        let p = dir.join("rclone");
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    /// `obscure` retried while exec fails with ETXTBSY: another test thread's fork can still hold
    /// the just-written script open for writing.
    fn obscure_t(bin: &Path, plain: &str) -> Result<String> {
        for _ in 0..50 {
            match obscure(bin, plain) {
                Err(e)
                    if e.chain().any(|c| {
                        c.downcast_ref::<std::io::Error>()
                            .is_some_and(|io| io.kind() == std::io::ErrorKind::ExecutableFileBusy)
                    }) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(20))
                }
                r => return r,
            }
        }
        obscure(bin, plain)
    }

    #[test]
    fn obscure_uses_stdin_only() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("argv");
        let bin = fake(
            tmp.path(),
            &format!(
                "echo \"$@\" > '{}'\nread -r line\nprintf '  OBS-%s\\n' \"$line\"",
                log.display()
            ),
        );
        assert_eq!(obscure_t(&bin, A).unwrap(), format!("OBS-{A}"));
        assert_eq!(fs::read_to_string(&log).unwrap(), "obscure -\n");
    }

    #[test]
    fn obscure_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = fake(tmp.path(), "cat >/dev/null; exit 3");
        let e = obscure_t(&bin, A).unwrap_err().to_string();
        assert!(e.contains("failed") && !e.contains(A), "{e}");
        let bin = fake(tmp.path(), "cat >/dev/null");
        assert!(obscure_t(&bin, A).is_err());
        assert!(obscure_t(&tmp.path().join("none"), A).is_err());
    }
}
