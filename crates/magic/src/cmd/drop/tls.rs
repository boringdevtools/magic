//! One-shot CA, leaf certificate and the TLS config (lane B).

use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, CidrSubnet, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, GeneralSubtree, IsCa, Issuer, KeyPair, KeyUsagePurpose,
    NameConstraints, date_time_ymd,
};
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{RootCertStore, ServerConfig};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::config::Paths;

const DAY: u64 = 86_400;
/// iOS refuses certificates from user-installed CAs that live longer than 825 days.
const LIFETIME_DAYS: u64 = 820;

/// Create CA + leaf for `names` (DNS names or IPs) and write them to the state dir (D4).
/// The CA key lives only in this function and is zeroized when it returns.
pub fn create(paths: &Paths, names: &[String]) -> Result<()> {
    if names.is_empty() {
        bail!("a certificate needs at least one name");
    }
    if let Some(bad) = names
        .iter()
        .find(|n| ServerName::try_from(n.as_str()).is_err())
    {
        bail!("not a host name or IP address: {bad:?}");
    }
    let ca_key = Zeroizing::new(KeyPair::generate()?);
    let params = ca_params(names)?;
    let ca = params.self_signed(&*ca_key)?;
    let (cert, mut key) = leaf(names, &Issuer::from_params(&params, &*ca_key))?;
    let key_pem = Zeroizing::new(key.serialize_pem());
    zeroize::Zeroize::zeroize(&mut key);

    private_dir(&paths.state)?;
    write_private(&paths.ca(), ca.der())?;
    write_private(&paths.cert(), (cert.pem() + &ca.pem()).as_bytes())?;
    write_private(&paths.key(), key_pem.as_bytes())
}

/// TLS 1.3 server config from the state dir (D5).
pub fn server_config(paths: &Paths) -> Result<Arc<ServerConfig>> {
    let chain = chain(paths)?;
    let file = paths.key();
    // The parse error is dropped on purpose: it could quote the key file.
    let key = PrivateKeyDer::from_pem_file(&file)
        .ok()
        .with_context(|| format!("cannot read the private key {}", file.display()))?;
    server_from(chain, key)
}

/// SHA-256 of a DER certificate as `AB:CD:…`, the form iOS shows.
pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// The leaf's notAfter in Unix seconds.
pub fn expires(paths: &Paths) -> Result<u64> {
    Ok(parse_leaf(&leaf_der(paths)?)?.0)
}

/// The leaf's DNS names and IP addresses, in certificate order.
pub fn names(paths: &Paths) -> Result<Vec<String>> {
    Ok(parse_leaf(&leaf_der(paths)?)?.1)
}

/// Whether the stored leaf and key work today for every one of `names`, trusting only
/// `ca.der`; `setup` keeps such a certificate.
pub fn valid(paths: &Paths, names: &[String]) -> bool {
    !names.is_empty() && verify(paths, names).is_ok()
}

fn verify(paths: &Paths, names: &[String]) -> Result<()> {
    server_config(paths)?; // the key belongs to the leaf
    let chain = chain(paths)?;
    let (end, intermediates) = chain.split_first().context("empty certificate file")?;
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(fs::read(paths.ca())?))?;
    let verifier =
        WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider()).build()?;
    for name in names {
        let name = ServerName::try_from(name.as_str())?;
        verifier.verify_server_cert(end, intermediates, &name, &[], UnixTime::now())?;
    }
    Ok(())
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn server_from(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<Arc<ServerConfig>> {
    let config = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
    Ok(Arc::new(config))
}

/// Common name, validity and nothing else; the callers add the rest.
fn base_params(common_name: &str) -> CertificateParams {
    let mut params = CertificateParams::default();
    params.distinguished_name = DistinguishedName::new();
    params
        .distinguished_name
        .push(DnType::CommonName, common_name);
    let yesterday = (unix_now() / DAY).saturating_sub(1);
    let date = |days| {
        let (y, m, d) = civil(days);
        date_time_ymd(y, m, d)
    };
    params.not_before = date(yesterday);
    params.not_after = date(yesterday + LIFETIME_DAYS);
    params
}

/// A CA that signs leaves only, and only for `names` (D4).
fn ca_params(names: &[String]) -> Result<CertificateParams> {
    let first = names.first().context("a certificate needs a name")?;
    let mut params = base_params(&format!("magic drop CA ({first})"));
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];

    let mut permitted = Vec::new();
    let (mut dns, mut v4, mut v6) = (false, false, false);
    for name in names {
        match name.parse::<IpAddr>() {
            Ok(ip) => {
                let bits = if ip.is_ipv4() { 32 } else { 128 };
                v4 |= ip.is_ipv4();
                v6 |= ip.is_ipv6();
                permitted.push(GeneralSubtree::IpAddress(CidrSubnet::from_addr_prefix(
                    ip, bits,
                )));
            }
            Err(_) => {
                dns = true;
                permitted.push(GeneralSubtree::DnsName(name.clone()));
            }
        }
    }
    // A name type without any constraint is unrestricted, so close the unused ones.
    if !dns {
        // `.invalid` never resolves (RFC 6761).
        permitted.push(GeneralSubtree::DnsName("invalid".into()));
    }
    let mut excluded = Vec::new();
    let mut exclude_all = |ip: IpAddr| {
        excluded.push(GeneralSubtree::IpAddress(CidrSubnet::from_addr_prefix(
            ip, 0,
        )));
    };
    if !v4 {
        exclude_all(std::net::Ipv4Addr::UNSPECIFIED.into());
    }
    if !v6 {
        exclude_all(std::net::Ipv6Addr::UNSPECIFIED.into());
    }
    params.name_constraints = Some(NameConstraints {
        permitted_subtrees: permitted,
        excluded_subtrees: excluded,
    });
    Ok(params)
}

fn leaf(names: &[String], issuer: &Issuer<'_, &KeyPair>) -> Result<(Certificate, KeyPair)> {
    let mut params = base_params("magic drop");
    params.subject_alt_names = CertificateParams::new(names.to_vec())?.subject_alt_names;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.use_authority_key_identifier_extension = true;
    let key = KeyPair::generate()?;
    let cert = params.signed_by(&key, issuer)?;
    Ok((cert, key))
}

fn private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("cannot restrict {}", dir.display()))?;
    }
    Ok(())
}

/// Temp file (created 0600) + rename, so readers see the old or the new content.
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().context("state file without a directory")?;
    let write = || -> std::io::Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(data)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    };
    write().with_context(|| format!("cannot write {}", path.display()))
}

fn chain(paths: &Paths) -> Result<Vec<CertificateDer<'static>>> {
    let file = paths.cert();
    CertificateDer::pem_file_iter(&file)
        .and_then(Iterator::collect)
        .with_context(|| format!("cannot read the certificate {}", file.display()))
}

fn leaf_der(paths: &Paths) -> Result<CertificateDer<'static>> {
    chain(paths)?
        .into_iter()
        .next()
        .context("no certificate in cert.pem")
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

/// Year, month, day of a day count since 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil(days: u64) -> (i32, u8, u8) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year as i32, month as u8, day as u8)
}

/// Inverse of [`civil`] for dates from 1970 on.
fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    let y = year - u64::from(month <= 2);
    let yoe = y % 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    y / 400 * 146_097 + doe - 719_468
}

/// Unix seconds of a `UTCTime` (0x17) or `GeneralizedTime` (0x18) in the `…Z` form.
fn der_time(tag: u8, s: &[u8]) -> Result<u64> {
    let year_digits = match tag {
        0x17 => 2,
        0x18 => 4,
        _ => bail!("certificate: not a time"),
    };
    let digits = s
        .strip_suffix(b"Z")
        .filter(|d| d.len() == year_digits + 10 && d.iter().all(u8::is_ascii_digit))
        .context("certificate: malformed time")?;
    let num = |d: &[u8]| d.iter().fold(0u64, |n, c| n * 10 + u64::from(c - b'0'));
    let (year, rest) = digits.split_at(year_digits);
    let mut year = num(year);
    if tag == 0x17 {
        year += if year < 50 { 2000 } else { 1900 };
    }
    let mut fields = rest.chunks(2).map(num);
    let mut next = || fields.next().unwrap_or(0);
    let (month, day, hour, min, sec) = (next(), next(), next(), next(), next());
    if year < 1970
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || min > 59
        || sec > 60
    {
        bail!("certificate: time out of range");
    }
    Ok(days_from_civil(year, month, day) * DAY + hour * 3600 + min * 60 + sec)
}

/// Reads one DER value after another; anything malformed or cut off is an error.
struct Der<'a>(&'a [u8]);

impl<'a> Der<'a> {
    fn next(&mut self) -> Result<(u8, &'a [u8])> {
        const BAD: &str = "certificate: malformed DER";
        let (&[tag, first], mut rest) = self.0.split_first_chunk::<2>().context(BAD)?;
        let mut len = usize::from(first);
        if first & 0x80 != 0 {
            let n = usize::from(first & 0x7f);
            if !(1..=3).contains(&n) || n > rest.len() {
                bail!(BAD);
            }
            let (bytes, after) = rest.split_at(n);
            len = bytes.iter().fold(0, |l, &b| (l << 8) | usize::from(b));
            rest = after;
        }
        if len > rest.len() {
            bail!(BAD);
        }
        let (value, after) = rest.split_at(len);
        self.0 = after;
        Ok((tag, value))
    }

    /// The content of the next value, which must have `tag`.
    fn expect(&mut self, tag: u8) -> Result<&'a [u8]> {
        match self.next()? {
            (t, value) if t == tag => Ok(value),
            _ => bail!("certificate: unexpected DER tag"),
        }
    }
}

/// notAfter and the subjectAltName DNS names and IPs of an X.509 v3 certificate.
fn parse_leaf(der: &[u8]) -> Result<(u64, Vec<String>)> {
    const SEQUENCE: u8 = 0x30;
    const SAN_OID: &[u8] = &[0x55, 0x1d, 0x11]; // 2.5.29.17
    let cert = Der(der).expect(SEQUENCE)?;
    let mut tbs = Der(Der(cert).expect(SEQUENCE)?);
    tbs.expect(0xa0)?; // version
    tbs.expect(0x02)?; // serial
    tbs.expect(SEQUENCE)?; // signature algorithm
    tbs.expect(SEQUENCE)?; // issuer
    let mut validity = Der(tbs.expect(SEQUENCE)?);
    validity.next()?; // notBefore
    let (tag, not_after) = validity.next()?;
    let not_after = der_time(tag, not_after)?;
    tbs.expect(SEQUENCE)?; // subject
    tbs.expect(SEQUENCE)?; // public key
    let extensions = loop {
        if let (0xa3, value) = tbs.next()? {
            break value;
        }
    };
    let mut extensions = Der(Der(extensions).expect(SEQUENCE)?);
    while !extensions.0.is_empty() {
        let mut extension = Der(extensions.expect(SEQUENCE)?);
        if extension.expect(0x06)? != SAN_OID {
            continue;
        }
        let mut value = extension.next()?;
        if value.0 == 0x01 {
            value = extension.next()?; // skip `critical`
        }
        if value.0 != 0x04 {
            bail!("certificate: malformed subjectAltName");
        }
        let mut entries = Der(Der(value.1).expect(SEQUENCE)?);
        let mut names = Vec::new();
        while !entries.0.is_empty() {
            let (tag, name) = entries.next()?;
            match tag {
                0x82 => names.push(std::str::from_utf8(name)?.to_string()),
                0x87 => {
                    let ip = <[u8; 4]>::try_from(name)
                        .map(IpAddr::from)
                        .or_else(|_| <[u8; 16]>::try_from(name).map(IpAddr::from))
                        .context("certificate: malformed IP address")?;
                    names.push(ip.to_string());
                }
                _ => {}
            }
        }
        return Ok((not_after, names));
    }
    bail!("certificate: no subjectAltName")
}

#[cfg(test)]
mod tests {
    use std::io;

    use rustls::pki_types::{CertificateDer, ServerName};
    use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection};

    use super::*;

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn built(names: &[&str]) -> (tempfile::TempDir, Paths) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths {
            state: tmp.path().join("drop"),
        };
        create(&paths, &strings(names)).unwrap();
        (tmp, paths)
    }

    /// In-memory handshake; the client trusts only `ca` and asks for `name`.
    fn handshake(server: Arc<ServerConfig>, ca: &[u8], name: &str) -> Result<(), rustls::Error> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(ca.to_vec()))?;
        let client = ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from(name.to_string()).unwrap();
        let mut c = ClientConnection::new(Arc::new(client), name)?;
        let mut s = ServerConnection::new(server)?;
        for _ in 0..10 {
            let mut up = Vec::new();
            while c.wants_write() {
                c.write_tls(&mut up).unwrap();
            }
            let mut up = io::Cursor::new(up);
            while (up.position() as usize) < up.get_ref().len() {
                s.read_tls(&mut up).unwrap();
                s.process_new_packets()?;
            }
            let mut down = Vec::new();
            while s.wants_write() {
                s.write_tls(&mut down).unwrap();
            }
            let mut down = io::Cursor::new(down);
            while (down.position() as usize) < down.get_ref().len() {
                c.read_tls(&mut down).unwrap();
                c.process_new_packets()?;
            }
            if !c.is_handshaking() && !s.is_handshaking() {
                assert_eq!(c.protocol_version(), Some(rustls::ProtocolVersion::TLSv1_3));
                return Ok(());
            }
        }
        panic!("handshake did not finish");
    }

    fn connect(paths: &Paths, name: &str) -> Result<(), rustls::Error> {
        let ca = std::fs::read(paths.ca()).unwrap();
        handshake(server_config(paths).unwrap(), &ca, name)
    }

    #[test]
    fn named_dns_verifies_and_others_fail() {
        let (_tmp, paths) = built(&["host.local", "nas.example"]);
        connect(&paths, "host.local").unwrap();
        connect(&paths, "nas.example").unwrap();
        assert!(connect(&paths, "other.local").is_err());
        assert!(connect(&paths, "192.168.1.5").is_err());
        assert!(connect(&paths, "fd00::5").is_err());
    }

    #[test]
    fn named_ip_verifies_and_others_fail() {
        let (_tmp, paths) = built(&["host.local", "192.168.1.5", "fd00::5"]);
        connect(&paths, "192.168.1.5").unwrap();
        connect(&paths, "fd00::5").unwrap();
        connect(&paths, "host.local").unwrap();
        assert!(connect(&paths, "192.168.1.6").is_err());
        assert!(connect(&paths, "fd00::6").is_err());
    }

    /// The CA key, were it ever to leak, cannot vouch for anything else.
    #[test]
    fn name_constraints_bind_the_ca() {
        // (CA names, permitted leaf, forbidden leaves)
        let cases: [(&[&str], &str, &[&str]); 4] = [
            (
                &["host.local"],
                "host.local",
                &["other.local", "10.0.0.9", "fd00::9"],
            ),
            (
                &["host.local", "192.168.1.5"],
                "192.168.1.5",
                &["192.168.1.6", "fd00::9"],
            ),
            (
                &["host.local", "fd00::5"],
                "fd00::5",
                &["fd00::6", "10.0.0.9"],
            ),
            (&["192.168.1.5"], "192.168.1.5", &["evil.example"]),
        ];
        for (ca_names, good, bad) in cases {
            let ca_key = KeyPair::generate().unwrap();
            let params = ca_params(&strings(ca_names)).unwrap();
            let ca = params.self_signed(&ca_key).unwrap();
            let issuer = Issuer::from_params(&params, &ca_key);
            let try_leaf = |name: &str| {
                let (leaf, key) = leaf(&strings(&[name]), &issuer).unwrap();
                let server = server_from(
                    vec![leaf.der().clone(), ca.der().clone()],
                    PrivateKeyDer::try_from(key.serialize_der()).unwrap(),
                )
                .unwrap();
                handshake(server, ca.der(), name)
            };
            try_leaf(good).unwrap();
            for name in bad {
                let err = format!("{:?}", try_leaf(name).unwrap_err());
                assert!(err.contains("NameConstraintViolation"), "{name}: {err}");
            }
        }
    }

    #[test]
    fn state_dir_holds_only_the_leaf_key_with_private_modes() {
        let (_tmp, paths) = built(&["host.local"]);
        // A second run replaces the files and tightens a loose directory.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&paths.state, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        create(&paths, &strings(&["host.local"])).unwrap();

        let mut files: Vec<String> = std::fs::read_dir(&paths.state)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        assert_eq!(files, ["ca.der", "cert.pem", "key.pem"]);

        let text = |p| String::from_utf8_lossy(&std::fs::read(p).unwrap()).into_owned();
        assert_eq!(text(paths.key()).matches("PRIVATE KEY-----").count(), 2);
        assert!(!text(paths.cert()).contains("PRIVATE"));
        assert!(!text(paths.ca()).contains("PRIVATE"));
        assert_eq!(text(paths.cert()).matches("BEGIN CERTIFICATE").count(), 2);
        // The one key on disk is the leaf's, not the CA's.
        server_config(&paths).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(paths.state.clone()), 0o700);
            for p in [paths.ca(), paths.cert(), paths.key()] {
                assert_eq!(mode(p), 0o600);
            }
        }
    }

    #[test]
    fn bad_names_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths {
            state: tmp.path().join("drop"),
        };
        for names in [&[][..], &[""], &["a b"], &["*.local"]] {
            assert!(create(&paths, &strings(names)).is_err(), "{names:?}");
        }
        assert!(!paths.key().exists());
    }

    #[test]
    fn fingerprint_is_sha256_with_colons() {
        assert_eq!(
            fingerprint(b"abc"),
            "BA:78:16:BF:8F:01:CF:EA:41:41:40:DE:5D:AE:22:23:\
             B0:03:61:A3:96:17:7A:9C:B4:10:FF:61:F2:00:15:AD"
        );
    }

    #[test]
    fn expires_and_names_come_from_the_leaf() {
        let (_tmp, paths) = built(&["host.local", "192.168.1.5", "fd00::5", "nas.example"]);
        assert_eq!(
            names(&paths).unwrap(),
            ["host.local", "192.168.1.5", "fd00::5", "nas.example"]
        );
        // notBefore = yesterday 00:00 UTC, notAfter = 820 days later.
        let today = unix_now() / 86_400;
        let end = expires(&paths).unwrap();
        assert_eq!(end % 86_400, 0);
        assert!(
            (today + 818..=today + 819).contains(&(end / 86_400)),
            "{end}"
        );
    }

    #[test]
    fn dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(19_782), (2024, 2, 29));
        assert_eq!(civil(20_089), (2025, 1, 1));
        assert_eq!(der_time(0x17, b"700101000000Z").unwrap(), 0);
        assert_eq!(der_time(0x17, b"240229120001Z").unwrap(), 1_709_208_001);
        assert_eq!(der_time(0x18, b"20500101000000Z").unwrap(), 2_524_608_000);
        for bad in [&b""[..], b"2402291200Z", b"24022912000xZ", b"241329120001Z"] {
            assert!(der_time(0x17, bad).is_err());
        }
    }

    #[test]
    fn malformed_certificates_are_errors() {
        let (_tmp, paths) = built(&["host.local", "10.0.0.1"]);
        let der = leaf_der(&paths).unwrap();
        for n in 0..der.len() {
            assert!(parse_leaf(&der[..n]).is_err(), "cut at {n}");
        }
        for i in 0..der.len() {
            let mut bad = der.to_vec();
            bad[i] ^= 0xff;
            let _ = parse_leaf(&bad); // no panic
        }
        assert!(parse_leaf(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]).is_err());
        std::fs::write(paths.cert(), "junk").unwrap();
        assert!(names(&paths).is_err());
        assert!(expires(&paths).is_err());
    }

    #[test]
    fn valid_tells_whether_setup_may_keep_the_certificate() {
        let (_tmp, paths) = built(&["host.local", "10.0.0.1"]);
        assert!(valid(&paths, &strings(&["host.local", "10.0.0.1"])));
        assert!(valid(&paths, &strings(&["host.local"])));
        assert!(!valid(&paths, &strings(&["host.local", "nas.example"])));
        assert!(!valid(&paths, &strings(&["10.0.0.2"])));
        assert!(!valid(&paths, &[]));

        // Another CA, or a key that does not belong to the leaf.
        let (_tmp2, other) = built(&["host.local"]);
        let names = strings(&["host.local"]);
        let ca = std::fs::read(paths.ca()).unwrap();
        std::fs::copy(other.ca(), paths.ca()).unwrap();
        assert!(!valid(&paths, &names));
        std::fs::write(paths.ca(), ca).unwrap();
        assert!(valid(&paths, &names));
        std::fs::copy(other.key(), paths.key()).unwrap();
        assert!(!valid(&paths, &names));
        std::fs::remove_file(paths.key()).unwrap();
        assert!(!valid(&paths, &names));
    }
}
