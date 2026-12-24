//! `magic update`: self-update from GitHub releases, plus the once-a-day
//! "update available" hint (cached in `~/.cache/magic`, never on stdout).

use anyhow::{Context, Result, bail};
use clap::Parser;
use sha2::{Digest, Sha256};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const ALIASES: [&str; 19] = [
    "ee", "eee", "rr", "bt", "pp", "ap", "bk", "sy", "slk", "tch", "pal", "dr", "shot", "cg", "tx",
    "vv", "vo", "mon", "au",
];
const REPO: &str = "boringdevtools/magic";
const DAY: u64 = 24 * 3600;
const MAX_DOWNLOAD: u64 = 200 * 1024 * 1024;

#[derive(Parser)]
#[command(
    name = "magic update",
    about = "Update magic in place from the latest GitHub release"
)]
struct Args {
    /// Only report whether a newer release exists
    #[arg(long)]
    check: bool,
    /// Install this release (e.g. 0.2.0 or v0.2.0), even if older
    #[arg(long, value_name = "VERSION")]
    version: Option<String>,
    /// Do not ask for confirmation
    #[arg(short, long)]
    yes: bool,
    /// Refresh the cached latest version quietly (used by the update hint)
    #[arg(long, hide = true)]
    refresh_cache: bool,
    /// Create missing alias symlinks beside this binary (run by `update` with the new binary)
    #[arg(long, hide = true)]
    link: bool,
}

// ---------- pure helpers ----------

/// Parsed release version; a prerelease sorts before its release.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub struct Version(u64, u64, u64, bool);

pub fn parse_version(s: &str) -> Option<Version> {
    let s = s.trim().trim_start_matches('v');
    let (core, pre) = match s.split_once(['-', '+']) {
        Some((c, _)) => (c, true),
        None => (s, false),
    };
    let mut it = core.split('.');
    let mut n = || it.next()?.parse::<u64>().ok();
    let v = Version(n()?, n()?, n()?, !pre);
    it.next().is_none().then_some(v)
}

pub fn target() -> Result<&'static str> {
    Ok(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-unknown-linux-musl",
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        (os, arch) => bail!("no prebuilt release for {os}/{arch}; build from source with cargo"),
    })
}

/// Must match the Package step of .github/workflows/magic-release.yml and site/public/install.sh.
pub fn asset_name(version: &str, target: &str) -> String {
    format!("magic-{}-{target}.tar.gz", version.trim_start_matches('v'))
}

pub fn tag_from_json(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let t = v.get("tag_name")?.as_str()?;
    parse_version(t)?;
    Some(t.to_string())
}

/// Checksum files look like `<hex>  <name>`; bare hashes work too.
pub fn parse_sha(text: &str) -> Option<String> {
    let h = text.split_whitespace().next()?.to_ascii_lowercase();
    (h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())).then_some(h)
}

pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Pull the file called `name` out of a release `.tar.gz` (`magic-<v>-<target>/<name>`).
pub fn extract_file(targz: &[u8], name: &str) -> Result<Option<Vec<u8>>> {
    let gz = flate2::read::GzDecoder::new(targz);
    let mut ar = tar::Archive::new(gz);
    for entry in ar.entries()? {
        let mut e = entry?;
        let p = e.path()?.into_owned();
        if p.file_name().is_some_and(|f| f == name) && e.header().entry_type().is_file() {
            let mut buf = Vec::new();
            e.read_to_end(&mut buf)?;
            return Ok(Some(buf));
        }
    }
    Ok(None)
}

fn perm_hint(dir: &Path) -> String {
    format!(
        "cannot write to {}.\n  fix: run `sudo magic update`, or reinstall into a directory you own:\n       curl -fsSL https://magic.boringdevtools.com/install.sh | sh",
        dir.display()
    )
}

/// Write `bytes` next to `exe` and rename over it (atomic on one filesystem). The temp name
/// includes the target's file name so replacing two binaries in one run cannot collide.
pub fn replace_binary(exe: &Path, bytes: &[u8]) -> Result<()> {
    let dir = exe.parent().context("executable has no parent dir")?;
    let base = exe
        .file_name()
        .map_or_else(|| "magic".to_string(), |f| f.to_string_lossy().into_owned());
    let tmp = dir.join(format!(".{base}.new.{}", std::process::id()));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&tmp, exe)
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_file(&tmp);
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            bail!("{}", perm_hint(dir));
        }
        return Err(e).context("replace executable");
    }
    Ok(())
}

/// Create missing alias symlinks (relative, to `magic`) in `dir`; never clobbers real files.
/// Returns the aliases that were created.
pub fn refresh_links(dir: &Path) -> Vec<&'static str> {
    let mut made = Vec::new();
    #[cfg(unix)]
    for a in ALIASES {
        let p = dir.join(a);
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => {
                if std::fs::read_link(&p).is_ok_and(|t| t == Path::new("magic")) {
                    continue;
                }
                let _ = std::fs::remove_file(&p);
            }
            Ok(_) => continue,
            Err(_) => {}
        }
        if std::os::unix::fs::symlink("magic", &p).is_ok() {
            made.push(a);
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
    made
}

// ---------- update hint cache ----------

#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub struct Cache {
    pub checked: u64,
    pub latest: String,
    pub hinted: u64,
}

impl Cache {
    pub fn parse(s: &str) -> Option<Cache> {
        let mut it = s.split_whitespace();
        Some(Cache {
            checked: it.next()?.parse().ok()?,
            latest: it.next()?.to_string(),
            hinted: it.next().and_then(|x| x.parse().ok()).unwrap_or(0),
        })
    }
    pub fn render(&self) -> String {
        format!("{} {} {}\n", self.checked, self.latest, self.hinted)
    }
}

/// The one-line hint, if the cached latest is newer and we have not hinted in a day.
pub fn hint_line(current: &str, c: &Cache, now: u64) -> Option<String> {
    let (cur, lat) = (parse_version(current)?, parse_version(&c.latest)?);
    (lat > cur && now.saturating_sub(c.hinted) >= DAY).then(|| {
        format!(
            "magic {} is available (you have {current}). Run: magic update",
            c.latest.trim_start_matches('v')
        )
    })
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn cache_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("magic").join("update-check"))
}

fn read_cache() -> Option<Cache> {
    Cache::parse(&std::fs::read_to_string(cache_path()?).ok()?)
}

fn write_cache(c: &Cache) {
    if let Some(p) = cache_path() {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(p, c.render());
    }
}

/// Print the update hint to stderr (interactive terminals only, at most daily) and
/// refresh the cache in a detached child when stale. Cheap, silent on any failure.
pub fn maybe_hint() {
    if std::env::var_os("MAGIC_NO_UPDATE_CHECK").is_some_and(|v| !v.is_empty() && v != "0")
        || !std::io::stderr().is_terminal()
        || !std::io::stdin().is_terminal()
    {
        return;
    }
    let mut c = read_cache().unwrap_or_default();
    let t = now();
    if let Some(line) = hint_line(env!("CARGO_PKG_VERSION"), &c, t) {
        eprintln!("{line}");
        c.hinted = t;
        write_cache(&c);
    }
    if t.saturating_sub(c.checked) >= DAY {
        // Stamp first so a slow/offline fetch is not retried on every run.
        c.checked = t;
        write_cache(&c);
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe)
                .args(["update", "--refresh-cache"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
    }
}

// ---------- network ----------

fn agent(secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(secs)))
        .user_agent(concat!("magic/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

enum NetErr {
    NotFound,
    RateLimited,
    Offline(String),
    Other(String),
}

fn get(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Vec<u8>, NetErr> {
    match agent.get(url).call() {
        Ok(mut r) => r
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|e| NetErr::Other(e.to_string())),
        Err(ureq::Error::StatusCode(404)) => Err(NetErr::NotFound),
        Err(ureq::Error::StatusCode(403 | 429)) => Err(NetErr::RateLimited),
        Err(ureq::Error::StatusCode(c)) => Err(NetErr::Other(format!("HTTP {c} from {url}"))),
        Err(e) => Err(NetErr::Offline(e.to_string())),
    }
}

fn net_msg(e: NetErr, what: &str) -> anyhow::Error {
    match e {
        NetErr::NotFound => anyhow::anyhow!("{what}: not found (does that release exist?)"),
        NetErr::RateLimited => anyhow::anyhow!(
            "{what}: GitHub rate limit reached. Try again later, or skip the lookup with\n  magic update --version <x.y.z>"
        ),
        NetErr::Offline(d) => anyhow::anyhow!("{what}: cannot reach the server (offline?): {d}"),
        NetErr::Other(d) => anyhow::anyhow!("{what}: {d}"),
    }
}

fn latest_tag(agent: &ureq::Agent) -> Result<String> {
    let url = std::env::var("MAGIC_API_URL")
        .unwrap_or_else(|_| format!("https://api.github.com/repos/{REPO}/releases/latest"));
    let body = get(agent, &url, 1024 * 1024).map_err(|e| net_msg(e, "checking for updates"))?;
    tag_from_json(&String::from_utf8_lossy(&body))
        .context("checking for updates: unexpected response from the release API")
}

fn confirm(prompt: &str) -> bool {
    eprint!("{prompt} [Y/n] ");
    let _ = std::io::stderr().flush();
    let mut s = String::new();
    std::io::stdin().read_line(&mut s).is_ok()
        && matches!(s.trim().to_ascii_lowercase().as_str(), "" | "y" | "yes")
}

/// True when no `magic-palette` sits beside the running `magic`.
fn palette_missing() -> bool {
    std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .ok()
        .and_then(|p| p.parent().map(|d| !d.join("magic-palette").exists()))
        .unwrap_or(false)
}

pub fn run(args: Vec<String>) -> Result<()> {
    let a = Args::try_parse_from(std::iter::once("magic update".to_string()).chain(args))
        .unwrap_or_else(|e| e.exit());
    let current = env!("CARGO_PKG_VERSION");

    if a.link {
        let exe = std::env::current_exe().context("locate the running magic binary")?;
        let made = refresh_links(exe.parent().context("magic binary has no directory")?);
        if !made.is_empty() {
            eprintln!("linked: {}", made.join(" "));
        }
        return Ok(());
    }

    if a.refresh_cache {
        if let Ok(tag) = latest_tag(&agent(5)) {
            let mut c = read_cache().unwrap_or_default();
            c.checked = now();
            c.latest = tag;
            write_cache(&c);
        }
        return Ok(());
    }

    let ag = agent(120);
    let (tag, pinned) = match &a.version {
        Some(v) => {
            parse_version(v).with_context(|| format!("'{v}' is not a version like 0.2.0"))?;
            (format!("v{}", v.trim_start_matches('v')), true)
        }
        None => (latest_tag(&ag)?, false),
    };
    let (cur, new) = (parse_version(current), parse_version(&tag));
    // Installs from before magic-palette shipped in the archive lack it: reinstall the same
    // release once so `magic update` is the one way to get it.
    let repair = !pinned && cur == new && !a.check && palette_missing();
    if !pinned && cur >= new && !repair {
        eprintln!("magic {current} is up to date.");
        return Ok(());
    }
    if a.check {
        eprintln!(
            "update available: {current} -> {}\nrun: magic update",
            tag.trim_start_matches('v')
        );
        return Ok(());
    }
    if pinned && cur == new {
        eprintln!("magic {current} is already installed.");
        return Ok(());
    }

    let exe = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .context("locate the running magic binary")?;
    let dir = exe
        .parent()
        .context("magic binary has no directory")?
        .to_path_buf();
    // Fail early (before downloading) when the directory is read-only for us.
    let probe = dir.join(format!(".magic.probe.{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => bail!("{}", perm_hint(&dir)),
        Err(e) => return Err(e).context("check install directory"),
    }

    let word = if repair {
        "magic-palette is missing: reinstall"
    } else if pinned && cur > new {
        "Downgrade"
    } else {
        "Update"
    };
    if !a.yes {
        if !std::io::stdin().is_terminal() {
            bail!("not a terminal: pass --yes to update without a prompt");
        }
        if !confirm(&format!(
            "{word} magic {current} -> {}?",
            tag.trim_start_matches('v')
        )) {
            eprintln!("cancelled.");
            return Ok(());
        }
    }

    let asset = asset_name(&tag, target()?);
    let base = std::env::var("MAGIC_DOWNLOAD_BASE")
        .unwrap_or_else(|_| format!("https://github.com/{REPO}/releases/download/{tag}"));
    eprintln!("downloading {asset} ...");
    let archive = get(&ag, &format!("{base}/{asset}"), MAX_DOWNLOAD)
        .map_err(|e| net_msg(e, &format!("downloading {asset}")))?;
    let sums = get(&ag, &format!("{base}/{asset}.sha256"), 64 * 1024)
        .map_err(|e| net_msg(e, "downloading checksum"))?;
    let want = parse_sha(&String::from_utf8_lossy(&sums)).context("malformed .sha256 file")?;
    let got = sha256_hex(&archive);
    if got != want {
        bail!("checksum mismatch for {asset} (expected {want}, got {got}); nothing was changed");
    }
    let bin = extract_file(&archive, "magic")?.context("release archive has no `magic` binary")?;
    let palette = extract_file(&archive, "magic-palette")?;
    replace_binary(&exe, &bin)?;
    eprintln!(
        "updated magic {current} -> {} ({})",
        tag.trim_start_matches('v'),
        exe.display()
    );
    // Aliases added in the new release are only known to the new binary: let it link them.
    let linked = std::process::Command::new(&exe)
        .args(["update", "--link"])
        .stdin(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !linked {
        let made = refresh_links(&dir);
        if !made.is_empty() {
            eprintln!("linked: {}", made.join(" "));
        }
    }
    if let Some(pal) = palette {
        replace_binary(&dir.join("magic-palette"), &pal)?;
        eprintln!(
            "updated magic-palette ({})",
            dir.join("magic-palette").display()
        );
        // A running daemon keeps the old code until it restarts; only hint, never kill.
        eprintln!("restart the palette: magic palette quit");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(parse_version("v0.2.0") > parse_version("0.1.9"));
        assert!(parse_version("1.0.0") > parse_version("1.0.0-rc1"));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("x.y.z"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
    }

    #[test]
    fn asset_names_match_release_workflow() {
        assert_eq!(
            asset_name("v0.1.0", "x86_64-unknown-linux-musl"),
            "magic-0.1.0-x86_64-unknown-linux-musl.tar.gz"
        );
        assert!(target().is_ok());
    }

    #[test]
    fn tag_json() {
        assert_eq!(
            tag_from_json(r#"{"tag_name":"v0.3.1","x":1}"#).as_deref(),
            Some("v0.3.1")
        );
        assert_eq!(tag_from_json(r#"{"message":"rate limit"}"#), None);
        assert_eq!(tag_from_json("nope"), None);
    }

    #[test]
    fn sha_parse() {
        let h = "a".repeat(64);
        assert_eq!(parse_sha(&format!("{h}  file.tar.gz\n")), Some(h.clone()));
        assert_eq!(parse_sha("short"), None);
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    fn make_targz(path: &str, data: &[u8]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        b.append_data(&mut h, path, data).unwrap();
        b.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn extract() {
        let a = make_targz("magic-0.1.0-x/magic", b"BIN");
        assert_eq!(extract_file(&a, "magic").unwrap().unwrap(), b"BIN");
        assert_eq!(extract_file(&a, "magic-palette").unwrap(), None);
        let none = make_targz("magic-0.1.0-x/readme", b"x");
        assert_eq!(extract_file(&none, "magic").unwrap(), None);
    }

    #[test]
    fn extract_palette_beside_magic() {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        for (n, d) in [("magic", &b"BIN"[..]), ("magic-palette", &b"PAL"[..])] {
            let mut h = tar::Header::new_gnu();
            h.set_size(d.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, format!("magic-0.1.0-x/{n}"), d)
                .unwrap();
        }
        let a = b.into_inner().unwrap().finish().unwrap();
        assert_eq!(extract_file(&a, "magic").unwrap().unwrap(), b"BIN");
        assert_eq!(extract_file(&a, "magic-palette").unwrap().unwrap(), b"PAL");
    }

    #[cfg(unix)]
    fn is_exec_perm(p: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }

    #[cfg(unix)]
    #[test]
    fn replace_and_links() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("magic");
        std::fs::write(&exe, b"old").unwrap();
        replace_binary(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert!(is_exec_perm(&exe));
        assert!(
            std::fs::read_dir(d.path()).unwrap().count() == 1,
            "temp file left behind"
        );

        std::fs::write(d.path().join("ee"), b"real file").unwrap();
        let made = refresh_links(d.path());
        assert_eq!(
            made,
            vec![
                "eee", "rr", "bt", "pp", "ap", "bk", "sy", "slk", "tch", "pal", "dr", "shot", "cg",
                "tx", "vv", "vo", "mon", "au"
            ]
        );
        assert_eq!(std::fs::read(d.path().join("ee")).unwrap(), b"real file");
        assert!(refresh_links(d.path()).is_empty());
    }

    #[test]
    fn hint() {
        let c = Cache {
            checked: 10,
            latest: "v0.2.0".into(),
            hinted: 0,
        };
        assert!(
            hint_line("0.1.0", &c, DAY + 1)
                .unwrap()
                .contains("magic update")
        );
        assert!(hint_line("0.2.0", &c, DAY + 1).is_none());
        let recent = Cache {
            hinted: 1000,
            ..c.clone()
        };
        assert!(hint_line("0.1.0", &recent, 1000 + 60).is_none());
        assert_eq!(Cache::parse(&c.render()), Some(c));
    }
}
