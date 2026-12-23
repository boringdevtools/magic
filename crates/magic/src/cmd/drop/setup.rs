//! `magic drop setup` and `key`: certificate names, the drop key and the printed guide.

use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};

use super::config::Paths;
use super::tls;
use crate::cmd::common;

/// What `apply` did.
#[derive(Debug)]
pub struct Outcome {
    /// Names in the certificate that is now on disk.
    pub names: Vec<String>,
    /// Requested names a kept certificate does not have.
    pub missing: Vec<String>,
    pub new_cert: bool,
    /// The replaced certificate could not be read, so its names were not carried over.
    pub names_lost: bool,
    /// Set only when a key was created; it is not stored anywhere.
    pub key: Option<String>,
}

/// `<first label of hostname>.local`, then `hosts`, validated, lowercase, without repeats.
pub fn names(hostname: &str, hosts: &[String]) -> Result<Vec<String>> {
    let label = hostname.trim().split('.').next().unwrap_or_default();
    let own = format!("{}.local", label.to_ascii_lowercase());
    let mut names = Vec::new();
    if is_dns_name(&own) {
        names.push(own);
    } else if hosts.is_empty() {
        bail!(
            "cannot make a .local name from the host name {:?}, pass --host",
            hostname.trim()
        );
    }
    for host in hosts {
        let name = match host.parse::<IpAddr>() {
            Ok(IpAddr::V6(_)) => bail!("--host: the receiver is IPv4 only: {host:?}"),
            Ok(ip) => ip.to_string(),
            Err(_) if is_dns_name(host) => host.to_ascii_lowercase(),
            Err(_) => bail!("--host: not a host name or IP address: {host:?}"),
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

/// Letter-digit-hyphen labels; a numeric last label is a mistyped IP address.
fn is_dns_name(name: &str) -> bool {
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    let last = name.rsplit('.').next().unwrap_or_default();
    name.len() <= 253 && name.split('.').all(label) && !last.bytes().all(|b| b.is_ascii_digit())
}

fn hostname() -> Result<String> {
    if let Ok(name) = fs::read_to_string("/proc/sys/kernel/hostname") {
        return Ok(name);
    }
    let out = Command::new("hostname")
        .output()
        .context("cannot run `hostname`")?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The names `setup` asks for on this machine.
pub fn wanted(hosts: &[String]) -> Result<Vec<String>> {
    names(&hostname()?, hosts)
}

/// Keep or create the certificate and the key (D4, D6).
pub fn apply(paths: &Paths, wanted: &[String], force: bool) -> Result<Outcome> {
    let kept = if force {
        None
    } else {
        tls::names(paths)
            .ok()
            .filter(|have| tls::valid(paths, have))
    };
    let new_cert = kept.is_none();
    let mut names_lost = false;
    let (names, missing) = match kept {
        Some(have) => {
            let missing = wanted.iter().filter(|n| !have.contains(n)).cloned();
            let missing = missing.collect();
            (have, missing)
        }
        None => {
            let mut names = wanted.to_vec();
            // A rebuild that was not asked for must not drop earlier `--host` names.
            if !force {
                match tls::names(paths) {
                    Ok(old) => {
                        for name in old {
                            let usable = name.parse::<IpAddr>().is_ok() || is_dns_name(&name);
                            if usable && !names.contains(&name) {
                                names.push(name);
                            }
                        }
                    }
                    Err(_) => names_lost = paths.cert().exists() || paths.ca().exists(),
                }
            }
            tls::create(paths, &names)?;
            (names, Vec::new())
        }
    };
    let key = if force || !has_key(paths) {
        Some(new_key(paths)?)
    } else {
        None
    };
    Ok(Outcome {
        names,
        missing,
        new_cert,
        names_lost,
        key,
    })
}

fn has_key(paths: &Paths) -> bool {
    fs::read_to_string(paths.auth())
        .is_ok_and(|s| s.trim().len() == 64 && s.trim().bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Make a new key, store its hash (the old key is dead from now on) and return it.
pub fn new_key(paths: &Paths) -> Result<String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|e| anyhow!("no random numbers: {e}"))?;
    let key = base32(&random);
    let mut line: String = Sha256::digest(key.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    line.push('\n');
    let dir = &paths.state;
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        // Created 0600; the rename makes the change atomic.
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(line.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(paths.auth())?;
        Ok(())
    };
    write().with_context(|| format!("cannot write {}", paths.auth().display()))?;
    Ok(key)
}

/// RFC 4648 base32, lowercase, without padding.
fn base32(data: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let (mut bits, mut n, mut out) = (0u32, 0u32, String::new());
    for &byte in data {
        bits = (bits << 8) | u32::from(byte);
        n += 8;
        while n >= 5 {
            n -= 5;
            out.push(char::from(ALPHABET[(bits >> n) as usize & 31]));
        }
    }
    if n > 0 {
        out.push(char::from(ALPHABET[(bits << (5 - n)) as usize & 31]));
    }
    out
}

fn url(name: &str, port: u16, path: &str) -> String {
    if name.contains(':') {
        format!("https://[{name}]:{port}{path}")
    } else {
        format!("https://{name}:{port}{path}")
    }
}

/// The text `setup` prints.
pub fn guide(out: &Outcome, port: u16, ca_fingerprint: &str) -> String {
    let first = out.names.first().map(String::as_str).unwrap_or_default();
    let mut g = String::new();
    if !out.missing.is_empty() {
        g += &format!(
            "The current certificate does not include: {}\n\
             It was kept. To add the names, run `magic drop setup --force` with the same --host \
             options.\nThat makes a new CA, which you must install on the phone again, and a new \
             key.\n\n",
            out.missing.join(", ")
        );
    }
    if out.names_lost {
        g += "The old certificate could not be read, so it is not known which names it had.\n\
              If you added names with --host before, run `magic drop setup --force` and pass --host \
              again.\n\n";
    }
    g += if out.new_cert {
        "New certificate created. If the phone has an older \"magic drop CA\" profile, remove it.\n\n"
    } else {
        "The existing certificate is still valid and was kept.\n\n"
    };
    g += "Start the receiver now, the phone needs it from step 1 on: `magic drop install` (runs in \
          the\nbackground) or `magic drop` (in a second terminal).\n\n";
    g += &format!(
        "1. On the iPhone, on the same network, open this address in Safari and continue past \
         the\n   certificate warning:\n\n   {}\n",
        url(first, port, "/ca.crt")
    );
    for other in out.names.iter().skip(1) {
        g += &format!("   or {}\n", url(other, port, "/ca.crt"));
    }
    g += &format!(
        "\n2. Install the downloaded profile: Settings > General > VPN & Device Management.\n\n\
         3. BEFORE you enable full trust, check that the SHA-256 fingerprint shown in the profile\n   \
         details is exactly this one. If it differs, remove the profile.\n\n   {ca_fingerprint}\n\n\
         4. Then enable full trust: Settings > General > About > Certificate Trust Settings.\n\n"
    );
    match &out.key {
        Some(key) => {
            g += &format!("Your key (shown only now, keep it secret):\n\n   {key}\n\n");
        }
        None => {
            g += "The key did not change. `magic drop key` makes a new one if you lost it.\n\n";
        }
    }
    let key = out.key.as_deref().unwrap_or("the key you already have");
    g += &format!(
        "5. In the Shortcuts app, create a shortcut named \"Send to Linux\" and turn on \
         Show in Share Sheet:\n   \
         a. Receive any input from Share Sheet\n   \
         b. Repeat with Each (item in Shortcut Input), and inside the loop:\n   \
         c. Get Contents of URL\n        \
         URL: {}\n        \
         Method: POST\n        \
         Header: X-Drop-Key = {key}\n        \
         Request Body: Form, with one field of type File named `file` = Repeat Item\n   \
         d. Show Notification: Contents of URL (still inside the loop; \"saved\" = the file \
         arrived,\n      \"error\" = it did not)\n",
        url(first, port, "/drop")
    );
    g
}

/// A terminal QR code from `qrencode`, if it is installed. The data only goes to its stdin.
fn qr(data: &str) -> Option<String> {
    if !common::have("qrencode") {
        return None;
    }
    let mut child = Command::new("qrencode")
        .args(["-t", "ANSIUTF8"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // Dropping stdin at the end of the statement closes the pipe.
    let sent = child.stdin.take()?.write_all(data.as_bytes());
    let out = child.wait_with_output().ok()?;
    (sent.is_ok() && out.status.success())
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `magic drop setup`.
pub fn setup(paths: &Paths, port: u16, wanted: &[String], force: bool) -> Result<()> {
    let out = apply(paths, wanted, force)?;
    let fingerprint = tls::fingerprint(&fs::read(paths.ca()).context("cannot read ca.der")?);
    print!("{}", guide(&out, port, &fingerprint));
    let first = out.names.first().map(String::as_str).unwrap_or_default();
    if let Some(code) = qr(&url(first, port, "/ca.crt")) {
        print!("\nQR code of the certificate address:\n{code}");
    }
    if let Some(code) = out.key.as_deref().and_then(qr) {
        print!("\nQR code of the key (to copy it to the phone):\n{code}");
    }
    restart_unit();
    Ok(())
}

/// The installed receiver still has the old certificate, or gave up without one.
fn restart_unit() {
    const UNIT: &str = "magic-drop.service";
    if !common::unit_dir().join(UNIT).exists() || !common::have("systemctl") {
        return;
    }
    let systemctl = |args: &[&str]| {
        Command::new("systemctl")
            .arg("--user")
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    systemctl(&["reset-failed", UNIT]);
    // `try-restart` would leave a failed unit down.
    let verb = if systemctl(&["is-enabled", UNIT]) {
        "restart"
    } else {
        "try-restart"
    };
    if !systemctl(&[verb, UNIT]) {
        eprintln!("magic drop: could not restart {UNIT}; see: systemctl --user status {UNIT}");
    }
}

/// `magic drop key`.
pub fn key(paths: &Paths) -> Result<()> {
    let key = new_key(paths)?;
    println!("New key (shown only now, keep it secret). The old key no longer works.");
    println!("\n   {key}\n");
    println!("Put it into the header X-Drop-Key of the Shortcut \"Send to Linux\".");
    if let Some(code) = qr(&key) {
        print!("\nQR code of the key:\n{code}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn state() -> (tempfile::TempDir, Paths) {
        let t = tempfile::tempdir().unwrap();
        let p = Paths {
            state: t.path().join("drop"),
        };
        (t, p)
    }

    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn names_are_validated_and_deduplicated() {
        let got = names("Box.lan\n", &s(&["NAS.example", "192.0.2.7", "box.local"])).unwrap();
        assert_eq!(got, s(&["box.local", "nas.example", "192.0.2.7"]));
        for bad in [
            "",
            "a b",
            "*.local",
            "-a.example",
            "a-.example",
            "a..b",
            "a.",
            "999.1.1.1",
            "host:80",
            "[::1]",
            "2001:db8::1",
            "a_b",
            &"a".repeat(64),
        ] {
            assert!(names("box", &s(&[bad])).is_err(), "{bad:?}");
        }
        assert!(names("", &[]).is_err());
        assert!(names("my_pc", &[]).is_err());
        assert_eq!(
            names("my_pc", &s(&["192.0.2.7"])).unwrap(),
            s(&["192.0.2.7"])
        );
    }

    #[test]
    fn base32_lowercase() {
        assert_eq!(base32(b""), "");
        assert_eq!(base32(b"f"), "my");
        assert_eq!(base32(b"foobar"), "mzxw6ytboi");
        assert_eq!(base32(&[0xff; 16]).len(), 26);
    }

    #[test]
    fn key_is_stored_as_a_hash_only() {
        use sha2::{Digest, Sha256};
        let (_t, p) = state();
        let a = new_key(&p).unwrap();
        let b = new_key(&p).unwrap();
        assert_ne!(a, b);
        assert_eq!(b.len(), 26);
        assert!(b.bytes().all(|c| matches!(c, b'a'..=b'z' | b'2'..=b'7')));
        let hex: String = Sha256::digest(b.as_bytes())
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect();
        assert_eq!(std::fs::read_to_string(p.auth()).unwrap(), hex + "\n");
        assert_eq!(mode(&p.auth()), 0o600);
        assert_eq!(mode(&p.state), 0o700);
        assert_eq!(std::fs::read_dir(&p.state).unwrap().count(), 1);
    }

    #[test]
    fn apply_keeps_a_valid_certificate_unless_forced() {
        let (_t, p) = state();
        let first = apply(&p, &s(&["box.local"]), false).unwrap();
        assert!(first.new_cert && first.key.is_some() && first.missing.is_empty());
        let ca = std::fs::read(p.ca()).unwrap();
        let auth = std::fs::read(p.auth()).unwrap();

        let again = apply(&p, &s(&["box.local", "nas.example"]), false).unwrap();
        assert!(!again.new_cert && again.key.is_none());
        assert_eq!(again.names, s(&["box.local"]));
        assert_eq!(again.missing, s(&["nas.example"]));
        assert_eq!(std::fs::read(p.ca()).unwrap(), ca);
        assert_eq!(std::fs::read(p.auth()).unwrap(), auth);

        let forced = apply(&p, &s(&["box.local", "nas.example"]), true).unwrap();
        assert!(forced.new_cert && forced.key.is_some());
        assert_eq!(forced.names, s(&["box.local", "nas.example"]));
        assert_ne!(std::fs::read(p.ca()).unwrap(), ca);
        assert_ne!(std::fs::read(p.auth()).unwrap(), auth);

        // A broken certificate is recreated, the key stays; a broken key file is replaced.
        let auth = std::fs::read(p.auth()).unwrap();
        std::fs::write(p.cert(), "junk").unwrap();
        let fixed = apply(&p, &s(&["box.local"]), false).unwrap();
        assert!(fixed.new_cert && fixed.key.is_none());
        assert_eq!(std::fs::read(p.auth()).unwrap(), auth);
        std::fs::write(p.auth(), "junk\n").unwrap();
        assert!(apply(&p, &s(&["box.local"]), false).unwrap().key.is_some());
    }

    #[test]
    fn a_rebuilt_certificate_keeps_the_earlier_names() {
        let (_t, p) = state();
        let first = apply(&p, &s(&["box.local", "nas.example", "192.0.2.7"]), false).unwrap();
        assert!(!first.names_lost);
        // Without its private key the certificate no longer works, but its names are readable.
        std::fs::remove_file(p.key()).unwrap();
        let fixed = apply(&p, &s(&["box.local", "new.example"]), false).unwrap();
        assert!(fixed.new_cert && !fixed.names_lost);
        assert_eq!(
            fixed.names,
            s(&["box.local", "new.example", "nas.example", "192.0.2.7"])
        );

        std::fs::write(p.cert(), "junk").unwrap();
        let lost = apply(&p, &s(&["box.local"]), false).unwrap();
        assert!(lost.new_cert && lost.names_lost);
        assert_eq!(lost.names, s(&["box.local"]));
        let g = guide(&lost, 5000, "AB");
        assert!(
            g.contains("--host") && g.contains("could not be read"),
            "{g}"
        );
    }

    #[test]
    fn guide_names_the_urls_fingerprint_and_steps() {
        let out = Outcome {
            names: s(&["box.local", "192.0.2.7", "2001:db8::1"]),
            missing: vec![],
            new_cert: true,
            names_lost: false,
            key: Some("thekey".into()),
        };
        let g = guide(&out, 5000, "AB:CD");
        for want in [
            "https://box.local:5000/ca.crt",
            "https://192.0.2.7:5000/ca.crt",
            "https://[2001:db8::1]:5000/ca.crt",
            "AB:CD",
            "thekey",
            "Settings > General > VPN & Device Management",
            "Settings > General > About > Certificate Trust Settings",
            "Send to Linux",
            "Receive any input from Share Sheet",
            "Repeat with Each",
            "Get Contents of URL",
            "https://box.local:5000/drop",
            "X-Drop-Key",
            "Form",
            "Repeat Item",
            "Show Notification",
        ] {
            assert!(g.contains(want), "{want}\n{g}");
        }
        let kept = Outcome {
            key: None,
            missing: s(&["nas.example"]),
            new_cert: false,
            ..out
        };
        let g = guide(&kept, 5000, "AB:CD");
        assert!(!g.contains("thekey"));
        assert!(g.contains("magic drop key") && g.contains("--force") && g.contains("nas.example"));
    }
}
