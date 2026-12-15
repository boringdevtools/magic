//! `magic-palette --mock` (`magic palette demo`): the real daemon in a normal window with sample
//! data and nothing real behind it. Owner: L2 mock.
//!
//! The parent process builds a throw-away root (XDG dirs, `HOME`, `bin/` stubs, seeded files),
//! installs the bundled kaihuman plugin there, starts the in-process fake GitHub/DeepL/Claude
//! server ([`server`]) seeded from [`fixture_repo`], then runs `magic-palette daemon` with an
//! environment that points everything at the root: `XDG_*`/`HOME`, `PATH` = stubs first,
//! `KAIHUMAN_GITHUB_API` = the fake, dead proxies for anything else, no D-Bus session (no
//! Secret Service), `MAGIC_PALETTE_MOCK=1` (in-memory keyrings in daemon and plugin). Writes land
//! in the fake server's memory and the root; both are gone on exit (`--keep` keeps the root).
//! (`unsafe_code` is forbidden, so the environment is set on the child, never on this process.)
//!
//! `--script <file>`: one command per line, sent over the daemon socket:
//! `show` `hide` `toggle` `key <k>` (`ctrl+k`, `enter`, `down`, a char) `type <text>`
//! `wait <ms>` `shot <file.png>` `open <plugin.view>` `theme <name>` `quit`; `#` comments.
//! The script ends with `quit`. Without a script, stdin lines drive it (Enter = toggle, `q`).

pub mod fixture_host;
pub mod fixture_repo;
pub mod server;

use std::collections::BTreeMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use palette_core::host::{hash, registry};
use palette_core::sock::{self, Cmd, Reply};

/// Set on the daemon and its plugins in mock mode (`palette_kaihuman::plugin::MOCK_ENV`).
pub const MOCK_ENV: &str = "MAGIC_PALETTE_MOCK";
/// Marker in a root kept with `--keep` (the stale-root sweep leaves it alone).
const KEEP_MARK: &str = ".keep";

/// This daemon runs under `--mock`.
pub fn active() -> bool {
    std::env::var_os(MOCK_ENV).is_some_and(|v| !v.is_empty())
}

/// Append `<what> <argv…>` to `MAGIC_PALETTE_MOCK_LOG` (effects the mock does not run).
pub fn log_effect(what: &str, argv: &[String]) {
    use std::io::Write;
    if let Some(p) = std::env::var_os("MAGIC_PALETTE_MOCK_LOG")
        && let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
    {
        let _ = writeln!(f, "{what} {}", argv.join(" "));
    }
}

/// `WAYLAND_DISPLAY` as an absolute socket path: a relative name resolves against
/// `XDG_RUNTIME_DIR`, which the mock replaces.
pub fn wayland_display(display: Option<&str>, runtime: Option<&str>) -> Option<String> {
    let d = display.filter(|d| !d.is_empty())?;
    if d.starts_with('/') {
        return Some(d.to_string());
    }
    let r = runtime.filter(|r| !r.is_empty())?;
    Some(format!("{}/{d}", r.trim_end_matches('/')))
}
/// Bearer token the fake server accepts.
pub const TOKEN: &str = "mock-token";
const PLUGIN_TOML: &str = include_str!("../../../../plugins/kaihuman/plugin.toml");
/// Anything not pointed at the fake goes through this dead proxy (fails at once).
const DEAD_PROXY: &str = "http://127.0.0.1:9";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub theme: Option<String>,
    pub script: Option<PathBuf>,
    /// Keep the root on exit (prints its path).
    pub keep: bool,
    pub debug: bool,
}

pub const USAGE: &str =
    "magic-palette --mock [--theme <name>] [--script <file>] [--keep] [--debug]";

/// Arguments after `--mock`.
pub fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |f: &str| it.next().cloned().ok_or(format!("{f} needs a value"));
        match a.as_str() {
            "--theme" => o.theme = Some(val("--theme")?),
            "--script" => o.script = Some(PathBuf::from(val("--script")?)),
            "--keep" => o.keep = true,
            "--debug" => o.debug = true,
            other => return Err(format!("unknown mock argument {other:?}")),
        }
    }
    Ok(o)
}

/// One script line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Send(Cmd),
    Wait(Duration),
    Theme(String),
    /// Delay every fake-server answer (ms; 0 = off).
    Latency(u64),
    /// `grim <png>` of the whole Wayland output (needs `grim` and a compositor, e.g. headless
    /// sway with `scale 2`); `shot` paints only the panel at scale 1.
    Grim(PathBuf),
}

/// Parse a script (relative `shot` paths resolve against `base`).
pub fn parse_script(text: &str, base: &Path) -> Result<Vec<Step>, String> {
    let mut out = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (cmd, arg) = match line.split_once(char::is_whitespace) {
            Some((c, a)) => (c, a.trim()),
            None => (line, ""),
        };
        let err = |m: &str| format!("script line {}: {m}: {raw:?}", n + 1);
        let need = |what: &str| {
            if arg.is_empty() {
                Err(err(&format!("{cmd} needs {what}")))
            } else {
                Ok(arg.to_string())
            }
        };
        let step = match cmd {
            "show" => Step::Send(Cmd::Show),
            "hide" => Step::Send(Cmd::Hide),
            "toggle" => Step::Send(Cmd::Toggle),
            "quit" => Step::Send(Cmd::Quit),
            "key" => Step::Send(Cmd::Key(need("a key")?)),
            "type" => Step::Send(Cmd::Key(format!("text:{}", need("text")?))),
            "open" => Step::Send(Cmd::Open(need("a view")?)),
            "edit" => {
                let p = PathBuf::from(need("a file")?);
                let p = if p.is_absolute() { p } else { base.join(p) };
                Step::Send(Cmd::Edit {
                    path: p.display().to_string(),
                    title: None,
                    wait: false,
                })
            }
            "theme" => {
                let t = need("a theme name or an inline table")?;
                theme_value(&t).map_err(|e| err(&e))?;
                Step::Theme(t)
            }
            "wait" => Step::Wait(Duration::from_millis(
                need("milliseconds")?
                    .parse()
                    .map_err(|_| err("wait wants milliseconds"))?,
            )),
            "shot" | "grim" => {
                let p = PathBuf::from(need("a file")?);
                let p = if p.is_absolute() { p } else { base.join(p) };
                if cmd == "grim" {
                    Step::Grim(p)
                } else {
                    Step::Send(Cmd::Shot(p.display().to_string()))
                }
            }
            "latency" => Step::Latency(
                need("milliseconds")?
                    .parse()
                    .map_err(|_| err("latency wants milliseconds"))?,
            ),
            _ => return Err(err("unknown command")),
        };
        out.push(step);
    }
    Ok(out)
}

/// A prepared mock root plus the fake server; removes the root on drop unless `keep`.
pub struct Mock {
    pub root: PathBuf,
    pub server: server::Server,
    keep: bool,
}

fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, text)
}

/// Script `theme` argument: a name, or an inline table (`{ name = "dark", overrides = { density =
/// "compact" } }`) written as `palette.toml`'s `theme`.
pub fn theme_value(arg: &str) -> Result<toml::Value, String> {
    if !arg.starts_with('{') {
        return Ok(toml::Value::String(arg.to_string()));
    }
    let mut t: toml::Table =
        toml::from_str(&format!("theme = {arg}")).map_err(|e| format!("theme table: {e}"))?;
    t.remove("theme").ok_or_else(|| "theme table".to_string())
}

/// `palette.toml` of the mock: kaihuman on, optional theme.
pub fn palette_toml(theme: Option<&str>) -> String {
    let mut t = String::new();
    if let Some(th) = theme {
        t.push_str(&format!(
            "theme = {}\n",
            toml::Value::String(th.to_string())
        ));
    }
    t.push_str("[plugins]\nenabled = [\"kaihuman\"]\n");
    t.push_str(QUICKLINKS);
    t
}

/// Quicklinks of the mock (`[[quicklink]]`, root search; the fake `xdg-open` logs the url).
const QUICKLINKS: &str = "\n[[quicklink]]\nname = \"Search docs.rs\"\nurl = \"https://docs.rs/releases/search?query={query}\"\nalias = \"rs\"\n\n[[quicklink]]\nname = \"Crates.io\"\nurl = \"https://crates.io/search?q={query}\"\nalias = \"crate\"\n";

/// Clipboard history of the mock (mode `v`; the watcher never runs in mock mode).
pub const CLIPBOARD: &[(&str, bool)] = &[
    ("cargo nextest run -p magic-palette -E 'test(/e2e/)'", true),
    ("https://magic.boringdevtools.com/palette", false),
    (
        "Thanks, the demo looks great. Shipping it on Monday.",
        false,
    ),
    (
        "fn main() {\n    println!(\"hello from the clipboard\");\n}\n",
        false,
    ),
];

/// The mock's clipboard image: a 640×360 PNG gradient.
fn mock_png() -> Vec<u8> {
    let img = image::RgbImage::from_fn(640, 360, |x, y| {
        image::Rgb([(x * 255 / 640) as u8, (y * 255 / 360) as u8, 160])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    let _ = img.write_to(&mut out, image::ImageFormat::Png);
    out.into_inner()
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Mock {
    /// Lay out `root` (must not exist or be empty) and start the fake server.
    pub fn prepare(root: &Path, opts: &Options) -> std::io::Result<Mock> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        // Private and new: a predictable name in a shared /tmp must not be pre-created by others.
        std::fs::DirBuilder::new().mode(0o700).create(root)?;
        if opts.keep {
            std::fs::write(root.join(KEEP_MARK), "")?;
        }
        for d in [
            "tmp",
            "config",
            "data",
            "state",
            "cache",
            "home",
            "bin",
            "run",
            "state/mock",
        ] {
            std::fs::create_dir_all(root.join(d))?;
        }
        std::fs::set_permissions(root.join("run"), std::fs::Permissions::from_mode(0o700))?;
        for (name, script) in fixture_host::BIN {
            let p = root.join("bin").join(name);
            std::fs::write(&p, script)?;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
        }
        for (rel, text) in fixture_host::HOME {
            write(&root.join(rel), text)?;
        }
        write(
            &root.join("config/magic/palette/palette.toml"),
            &palette_toml(opts.theme.as_deref()),
        )?;
        write(
            &root.join("config/kaihuman/palette.json"),
            &format!(
                "{{\"repo\":\"{}\",\"repos\":[\"{0}\"]}}",
                fixture_repo::REPO_NAME
            ),
        )?;
        install_kaihuman(&root.join("data"))?;
        let now = now_secs();
        let mut clip = palette_base::clipboard::store::Store::default();
        for (i, (text, pin)) in CLIPBOARD.iter().enumerate().rev() {
            clip.add(text, now - 60 * i as i64, 100, 30);
            if *pin {
                clip.toggle_pin(text);
            }
        }
        let clip_file = root.join("state/magic/palette/clipboard.json");
        clip.save(&clip_file)?;
        // One image copy (a generated 640×360 gradient): the newest unpinned entry.
        palette_base::clipboard::store::Store::record_image(
            &clip_file,
            &mock_png(),
            "image/png",
            now - 150,
            100,
            30,
        )?;
        let canned = fixture_repo::API
            .iter()
            .map(|(k, v)| (k.to_string(), fixture_repo::expand_times(v, now)))
            .collect();
        let files = fixture_repo::REPO
            .iter()
            .map(|(p, t)| (p.to_string(), t.to_string()));
        let server = server::Server::start(TOKEN, fixture_repo::REPO_NAME, files, canned)?;
        Ok(Mock {
            root: root.to_path_buf(),
            server,
            keep: opts.keep,
        })
    }

    /// The daemon's environment overrides (`None` = remove the variable).
    pub fn env(&self) -> BTreeMap<String, Option<String>> {
        let root = self.root.display().to_string();
        let api = self.server.base();
        let mut e: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut set = |k: &str, v: String| {
            e.insert(k.to_string(), Some(v));
        };
        for (k, d) in [
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_RUNTIME_DIR", "run"),
            ("HOME", "home"),
        ] {
            set(k, format!("{root}/{d}"));
        }
        for (k, v) in fixture_host::ENV {
            set(k, v.replace("{root}", &root).replace("{api}", &api));
        }
        let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
        set("PATH", format!("{root}/bin:{path}"));
        set("TMPDIR", format!("{root}/tmp"));
        let wl = wayland_display(
            std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
            std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
        );
        if let Some(wl) = wl {
            set("WAYLAND_DISPLAY", wl);
        }
        set(MOCK_ENV, "1".into());
        set("KAIHUMAN_GITHUB_API", api.clone());
        set("KAIHUMAN_GITHUB_TOKEN", TOKEN.into());
        set("MAGIC_EE_NO_KEYRING", "1".into());
        for k in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            set(k, DEAD_PROXY.into());
        }
        set("NO_PROXY", "127.0.0.1,localhost".into());
        set("no_proxy", "127.0.0.1,localhost".into());
        if std::env::var_os(crate::shell::SHELL_ENV).is_none() {
            set(crate::shell::SHELL_ENV, "winit".into());
        }
        for k in [
            "DBUS_SESSION_BUS_ADDRESS",
            "SSH_AUTH_SOCK",
            "GITHUB_TOKEN",
            "GH_TOKEN",
            "SLACK_USER_TOKEN",
            "MAGIC_PALETTE_DEFAULT_URL",
            "MAGIC_EE_KEY",
            "MAGIC_EE_KEY_FILE",
            "KAIHUMAN_GITHUB_TOKEN_FILE",
            "VISUAL",
            "EDITOR",
            "SWAYSOCK",
        ] {
            e.insert(k.to_string(), None);
        }
        e
    }

    /// `exe daemon` with [`Mock::env`].
    pub fn daemon(&self, exe: &Path, debug: bool) -> Command {
        let mut c = Command::new(exe);
        c.arg("daemon");
        if debug {
            c.arg("--debug");
        }
        for (k, v) in self.env() {
            match v {
                Some(v) => c.env(k, v),
                None => c.env_remove(k),
            };
        }
        c.stdin(Stdio::null());
        c
    }

    pub fn socket(&self) -> PathBuf {
        self.root.join("run/magic/palette.sock")
    }

    pub fn settings_file(&self) -> PathBuf {
        self.root.join("config/magic/palette/palette.toml")
    }

    /// Wait for the daemon socket (`false` after `timeout` or when `child` exited).
    pub fn wait_socket(&self, child: &mut Child, timeout: Duration) -> bool {
        let t = Instant::now();
        while t.elapsed() < timeout {
            if self.socket().exists() && sock::send(&self.socket(), &Cmd::Hide).is_ok() {
                return true;
            }
            if matches!(child.try_wait(), Ok(Some(_))) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// Run script steps against the daemon.
    pub fn run_script(&self, steps: &[Step]) -> Result<(), String> {
        for s in steps {
            match s {
                Step::Wait(d) => std::thread::sleep(*d),
                Step::Theme(name) => {
                    let p = self.settings_file();
                    let text = std::fs::read_to_string(&p).unwrap_or_default();
                    let mut t: toml::Table = toml::from_str(&text).map_err(|e| e.to_string())?;
                    t.insert("theme".into(), theme_value(name)?);
                    let tmp = p.with_extension("toml.tmp");
                    std::fs::write(&tmp, toml::to_string(&t).map_err(|e| e.to_string())?)
                        .and_then(|_| std::fs::rename(&tmp, &p))
                        .map_err(|e| e.to_string())?;
                    self.send(&Cmd::Reload)?;
                }
                Step::Send(c) => self.send(c)?,
                Step::Latency(ms) => self.server.set_latency(*ms),
                Step::Grim(p) => {
                    let st = std::process::Command::new("grim")
                        .arg(p)
                        .stdin(std::process::Stdio::null())
                        .status()
                        .map_err(|e| format!("grim: {e}"))?;
                    if !st.success() {
                        return Err(format!("grim {}: {st}", p.display()));
                    }
                }
            }
        }
        Ok(())
    }

    fn send(&self, c: &Cmd) -> Result<(), String> {
        match sock::send(&self.socket(), c) {
            Ok(Reply::Ok) => Ok(()),
            Ok(Reply::Err(e)) => Err(format!("{c:?}: {e}")),
            Err(e) => Err(format!("{c:?}: {e}")),
        }
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        if self.keep {
            eprintln!("magic-palette: mock root kept: {}", self.root.display());
        } else {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

/// What `magic palette plugin install kaihuman` leaves behind (copy + lock entry).
fn install_kaihuman(data: &Path) -> std::io::Result<()> {
    let dir = data.join("magic/palette/plugins/default/kaihuman");
    write(&dir.join("plugin.toml"), PLUGIN_TOML)?;
    let mut lock = registry::Lock::default();
    lock.plugin.insert(
        registry::lock_key("kaihuman", "default"),
        registry::LockEntry {
            url: "https://github.com/boringdevtools/magic".into(),
            commit: "0".repeat(40),
            sha256: hash::dir_sha256(&dir).map_err(std::io::Error::other)?,
        },
    );
    write(
        &data.join("magic/palette/lock.toml"),
        &registry::lock_to_string(&lock),
    )
}

/// Fresh root under the temp dir; stale roots of dead runs (Ctrl+C) are removed first.
fn fresh_root() -> PathBuf {
    let tmp = std::env::temp_dir();
    if let Ok(rd) = std::fs::read_dir(&tmp) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let pid = name
                .strip_prefix("magic-palette-mock-")
                .and_then(|r| r.split('-').next())
                .and_then(|p| p.parse::<u32>().ok());
            // Dead pid (Linux), no `--keep` marker, untouched for an hour (another PID
            // namespace sharing /tmp may still use a younger one).
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > Duration::from_secs(3600));
            if let Some(pid) = pid
                && cfg!(target_os = "linux")
                && old
                && !Path::new(&format!("/proc/{pid}")).exists()
                && !e.path().join(KEEP_MARK).exists()
            {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    tmp.join(format!(
        "magic-palette-mock-{}-{}",
        std::process::id(),
        palette_core::sock::now_ms()
    ))
}

/// `magic-palette --mock …`: exit code.
pub fn run(opts: Options) -> i32 {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("magic-palette: mock: {e}");
            return 1;
        }
    };
    let script = match &opts.script {
        None => None,
        Some(p) => {
            let base = p
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_default();
            let base = std::fs::canonicalize(&base).unwrap_or(base);
            match std::fs::read_to_string(p)
                .map_err(|e| format!("{}: {e}", p.display()))
                .and_then(|t| parse_script(&t, &base))
            {
                Ok(s) => Some(s),
                Err(e) => {
                    eprintln!("magic-palette: {e}");
                    return 2;
                }
            }
        }
    };
    let mock = match Mock::prepare(&fresh_root(), &opts) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("magic-palette: mock setup: {e}");
            return 1;
        }
    };
    let mut child = match mock.daemon(&exe, opts.debug).spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("magic-palette: mock daemon: {e}");
            return 1;
        }
    };
    if !mock.wait_socket(&mut child, Duration::from_secs(20)) {
        eprintln!("magic-palette: the mock daemon did not come up");
        let _ = child.kill();
        let _ = child.wait();
        return 1;
    }
    let mut code = 0;
    match script {
        Some(steps) => {
            if let Err(e) = mock.run_script(&steps) {
                eprintln!("magic-palette: {e}");
                code = 1;
            }
            let _ = mock.send(&Cmd::Quit);
        }
        None => {
            let _ = mock.send(&Cmd::Show);
            eprintln!(
                "magic-palette: mock palette (sample data, nothing real is touched; root {}).\n\
                 Enter = toggle, q + Enter = quit.",
                mock.root.display()
            );
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                let c = match line.trim() {
                    "q" | "quit" | "exit" => Cmd::Quit,
                    "" | "t" | "toggle" => Cmd::Toggle,
                    "s" | "show" => Cmd::Show,
                    "h" | "hide" => Cmd::Hide,
                    _ => {
                        eprintln!("Enter = toggle, q = quit");
                        continue;
                    }
                };
                let quit = c == Cmd::Quit;
                if mock.send(&c).is_err() || quit {
                    break;
                }
            }
            let _ = mock.send(&Cmd::Quit);
        }
    }
    let t = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => {
                if !s.success() && code == 0 {
                    code = s.code().unwrap_or(1);
                }
                break;
            }
            Ok(None) if t.elapsed() > Duration::from_secs(10) => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break,
        }
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn args() {
        assert_eq!(parse_args(&[]), Ok(Options::default()));
        let o = parse_args(&s(&["--theme", "warm", "--script", "a.txt", "--keep"])).unwrap();
        assert_eq!(o.theme.as_deref(), Some("warm"));
        assert_eq!(o.script, Some(PathBuf::from("a.txt")));
        assert!(o.keep && !o.debug);
        assert!(parse_args(&s(&["--theme"])).is_err());
        assert!(parse_args(&s(&["--nope"])).is_err());
    }

    #[test]
    fn bundled_manifest_declares_every_kaihuman_mode() {
        let m: toml::Table = toml::from_str(PLUGIN_TOML).unwrap();
        let mut ids: Vec<&str> = m["mode"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap())
            .collect();
        ids.sort_unstable();
        let mut want: Vec<&str> = palette_kaihuman::plugin::MODE_IDS
            .iter()
            .copied()
            .filter(|id| *id != "actions")
            .collect();
        want.sort_unstable();
        assert_eq!(ids, want);
    }

    #[test]
    fn script() {
        let steps = parse_script(
            "# demo\nshow\nwait 200\ntype todo\nkey down\nkey ctrl+k\nshot out/a.png\ngrim g.png\nlatency 900\nedit n.md\ntheme midnight\nopen kaihuman.braindump\nquit\n",
            Path::new("/b"),
        )
        .unwrap();
        assert_eq!(
            steps,
            vec![
                Step::Send(Cmd::Show),
                Step::Wait(Duration::from_millis(200)),
                Step::Send(Cmd::Key("text:todo".into())),
                Step::Send(Cmd::Key("down".into())),
                Step::Send(Cmd::Key("ctrl+k".into())),
                Step::Send(Cmd::Shot("/b/out/a.png".into())),
                Step::Grim("/b/g.png".into()),
                Step::Latency(900),
                Step::Send(Cmd::Edit {
                    path: "/b/n.md".into(),
                    title: None,
                    wait: false,
                }),
                Step::Theme("midnight".into()),
                Step::Send(Cmd::Open("kaihuman.braindump".into())),
                Step::Send(Cmd::Quit),
            ]
        );
        for bad in [
            "wait soon",
            "key",
            "frob",
            "shot",
            "grim",
            "latency x",
            "edit",
            "theme { name = ",
        ] {
            assert!(parse_script(bad, Path::new("/")).is_err(), "{bad}");
        }
    }

    #[test]
    fn theme_step_takes_a_name_or_an_inline_table() {
        assert_eq!(theme_value("warm"), Ok(toml::Value::String("warm".into())));
        let v = theme_value("{ name = \"dark\", overrides = { density = \"compact\" } }").unwrap();
        assert_eq!(v["overrides"]["density"].as_str(), Some("compact"));
        assert!(theme_value("{ name = ").is_err());
    }

    #[test]
    fn prepare_isolates_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("m");
        let opts = Options {
            theme: Some("midnight".into()),
            keep: true,
            ..Options::default()
        };
        let m = Mock::prepare(&root, &opts).unwrap();
        let env = m.env();
        let r = root.display().to_string();
        let get = |k: &str| env.get(k).cloned().flatten().unwrap_or_default();
        for k in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
            "XDG_RUNTIME_DIR",
            "HOME",
            "EEE_HISTORY_FILE",
        ] {
            assert!(get(k).starts_with(&r), "{k} = {}", get(k));
        }
        assert!(get("PATH").starts_with(&format!("{r}/bin:")));
        assert!(get("KAIHUMAN_GITHUB_API").starts_with("http://127.0.0.1:"));
        assert!(get("MAGIC_PALETTE_DEEPL_URL").starts_with("http://127.0.0.1:"));
        assert!(get("MAGIC_PALETTE_CLAUDE_API").starts_with("http://127.0.0.1:"));
        assert_eq!(get("HTTPS_PROXY"), DEAD_PROXY);
        assert_eq!(get(MOCK_ENV), "1");
        // No session bus = no Secret Service; tokens from the real environment are removed.
        assert_eq!(env.get("DBUS_SESSION_BUS_ADDRESS"), Some(&None));
        assert_eq!(env.get("GITHUB_TOKEN"), Some(&None));
        // Layout: settings, plugin install, stubs, seeded home.
        let toml = std::fs::read_to_string(m.settings_file()).unwrap();
        let st = palette_core::settings::Settings::parse(&toml).unwrap();
        assert!(st.plugin_enabled("kaihuman"));
        assert_eq!(st.theme.unwrap().name(), Some("midnight"));
        let paths = palette_core::paths::Paths::from(&palette_core::paths::Env {
            home: Some(get("HOME")),
            config: Some(get("XDG_CONFIG_HOME")),
            data: Some(get("XDG_DATA_HOME")),
            state: Some(get("XDG_STATE_HOME")),
            cache: Some(get("XDG_CACHE_HOME")),
            runtime: Some(get("XDG_RUNTIME_DIR")),
            uid: 0,
        });
        let (ok, bad) = registry::enabled(&paths, &["kaihuman".to_string()]);
        assert!(
            bad.is_empty(),
            "{:?}",
            bad.iter().map(|b| b.message()).collect::<Vec<_>>()
        );
        assert_eq!(ok[0].manifest.name, "kaihuman");
        assert!(root.join("bin/nmcli").is_file());
        // The fake serves the seeded repository.
        let (first, text) = fixture_repo::REPO[0];
        assert_eq!(m.server.file(first).as_deref(), Some(text));
        drop(m);
        assert!(root.join(KEEP_MARK).exists(), "--keep marker");
    }

    #[test]
    fn wayland_display_made_absolute() {
        assert_eq!(
            wayland_display(Some("wayland-1"), Some("/run/user/1000/")),
            Some("/run/user/1000/wayland-1".into())
        );
        assert_eq!(wayland_display(Some("/tmp/w"), None), Some("/tmp/w".into()));
        assert_eq!(wayland_display(Some("wayland-1"), None), None);
        assert_eq!(wayland_display(None, Some("/run")), None);
    }

    #[test]
    fn prepare_refuses_an_existing_root() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(Mock::prepare(tmp.path(), &Options::default()).is_err());
    }

    #[test]
    fn plugin_keyring_hook() {
        // The plugin side of `MAGIC_PALETTE_MOCK`: an in-memory store, set/get round trip.
        let s = palette_kaihuman::plugin::secrets_for(true);
        s.set("kaihuman", "github", "x").unwrap();
        assert_eq!(s.get("kaihuman", "github").unwrap().as_deref(), Some("x"));
        assert_eq!(palette_kaihuman::plugin::MOCK_ENV, MOCK_ENV);
    }
}
