//! Pure grouping: process → application. No I/O here; fixtures in tests.
//!
//! Order: systemd cgroup unit (app-*.scope / app-*@*.service from desktop
//! launchers, flatpak, snap, plain services) → desktop entry name; otherwise
//! the process-tree root within the same cgroup, keyed by bundle/exe name.

use std::collections::HashMap;
use std::path::Path;

/// One process as the grouper sees it.
#[derive(Clone, Debug, Default)]
pub struct Proc {
    pub pid: u32,
    pub ppid: Option<u32>,
    pub name: String,
    pub exe: Option<String>,
    /// cgroup v2 path (`/user.slice/.../app-foo-12.scope`), if known.
    pub cgroup: Option<String>,
    pub cpu: f32,
    pub rss: u64,
    /// Disk bytes read + written since the previous sample.
    pub io: u64,
}

/// Where a cgroup unit says a process belongs.
#[derive(Debug, PartialEq, Eq)]
pub enum Origin {
    /// Desktop app: candidate app ids, best guess last.
    App(Vec<String>),
    Service(String),
    /// Session scope, root cgroup, unknown: use the process tree.
    Tree,
}

/// cgroup v2 path from `/proc/<pid>/cgroup` contents (`0::/path`).
pub fn cgroup_path(contents: &str) -> Option<String> {
    contents
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .map(str::to_string)
}

/// systemd unit-name unescape (`\x2d` → `-`).
pub fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1] == b'x'
            && let Ok(v) = u8::from_str_radix(&s[i + 2..i + 4], 16)
        {
            out.push(v);
            i += 4;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_random(t: &str) -> bool {
    !t.is_empty() && t.chars().all(|c| c.is_ascii_hexdigit())
}

/// Classify the last component of a cgroup path.
pub fn origin(cgroup: &str) -> Origin {
    let unit = cgroup.rsplit('/').next().unwrap_or("");
    if unit.is_empty() || unit.starts_with("session-") {
        return Origin::Tree;
    }
    if unit == "init.scope" {
        return Origin::Service("systemd".into());
    }
    if let Some(rest) = unit.strip_prefix("snap.") {
        let id = rest.split('.').next().unwrap_or(rest);
        return Origin::App(vec![unescape(id)]);
    }
    let (stem, scope) = if let Some(s) = unit.strip_suffix(".scope") {
        (s, true)
    } else if let Some(s) = unit.strip_suffix(".service") {
        (s, false)
    } else {
        return Origin::Tree;
    };
    let Some(app) = stem.strip_prefix("app-") else {
        let name = stem.split('@').next().unwrap_or(stem);
        return Origin::Service(unescape(name));
    };
    // app[-<launcher>]-<id>[@<random>].service | app[-<launcher>]-<id>-<random>.scope
    let mut toks: Vec<&str> = app.split('@').next().unwrap_or(app).split('-').collect();
    if scope && toks.len() > 1 && toks.last().is_some_and(|t| is_random(t)) {
        toks.pop();
    }
    let all = unescape(&toks.join("-"));
    // D-Bus activated: app-dbus\x2d:1.2\x2dorg.foo.Bar@0.service
    if let Some(r) = all.strip_prefix("dbus-:") {
        let id = r.split_once('-').map_or(r, |(_, id)| id);
        return Origin::App(vec![id.to_string()]);
    }
    let mut c = vec![all];
    if toks.len() > 1 {
        c.push(unescape(&toks[1..].join("-")));
    }
    Origin::App(c)
}

/// Desktop entries: id → Name, Exec basename → Name.
#[derive(Default, Debug)]
pub struct DesktopIndex {
    by_id: HashMap<String, String>,
    by_exec: HashMap<String, String>,
}

/// `(Name, Exec basename)` of a `.desktop` file; `None` if hidden/unnamed.
pub fn parse_desktop(contents: &str) -> Option<(String, Option<String>)> {
    let mut in_entry = false;
    let (mut name, mut exec) = (None, None);
    for l in contents.lines() {
        let l = l.trim();
        if l.starts_with('[') {
            in_entry = l == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(v) = l.strip_prefix("Name=") {
            name.get_or_insert_with(|| v.to_string());
        } else if let Some(v) = l.strip_prefix("Exec=") {
            exec.get_or_insert_with(|| exec_basename(v));
        } else if l == "Hidden=true" {
            return None;
        }
    }
    Some((name?, exec.flatten()))
}

/// First real program of an Exec line (skips `env` and `VAR=x`); `None` for
/// flatpak/snap wrappers, which say nothing about the app's own exe.
fn exec_basename(exec: &str) -> Option<String> {
    let prog = exec
        .split_whitespace()
        .map(|t| t.trim_matches('"'))
        .find(|t| *t != "env" && !t.contains('='))?;
    let base = prog.rsplit('/').next()?.to_string();
    (!matches!(base.as_str(), "flatpak" | "snap" | "sh" | "bash")).then_some(base)
}

impl DesktopIndex {
    /// Add one file; `id` is its basename without `.desktop`. First wins.
    pub fn add(&mut self, id: &str, contents: &str) {
        let Some((name, exec)) = parse_desktop(contents) else {
            return;
        };
        self.by_id
            .entry(id.to_ascii_lowercase())
            .or_insert(name.clone());
        if let Some(e) = exec {
            self.by_exec.entry(e).or_insert(name);
        }
    }

    /// Name for an app id: exact (case-insensitive), then last dotted part.
    pub fn by_id(&self, id: &str) -> Option<&str> {
        let id = id.to_ascii_lowercase();
        self.by_id
            .get(&id)
            .or_else(|| {
                let tail = id.rsplit('.').next()?;
                self.by_id.get(tail)
            })
            .map(String::as_str)
    }

    pub fn by_exec(&self, exe: &str) -> Option<&str> {
        self.by_exec.get(exe).map(String::as_str)
    }
}

/// Group key for a process without a usable cgroup: outermost macOS
/// `.app` bundle, else exe basename, else process name.
pub fn exe_key(p: &Proc) -> String {
    if let Some(exe) = &p.exe {
        let exe = exe.trim_end_matches(" (deleted)");
        if let Some(b) = Path::new(exe)
            .components()
            .filter_map(|c| c.as_os_str().to_str())
            .find_map(|c| c.strip_suffix(".app"))
        {
            return b.to_string();
        }
        if let Some(b) = exe.rsplit('/').next().filter(|b| !b.is_empty()) {
            return b.to_string();
        }
    }
    p.name.clone()
}

/// Parents that end a tree walk: init, session/login plumbing, shells.
fn is_boundary(p: &Proc) -> bool {
    p.pid <= 1
        || matches!(
            exe_key(p).as_str(),
            "systemd"
                | "init"
                | "launchd"
                | "kthreadd"
                | "login"
                | "sshd"
                | "sshd-session"
                | "sudo"
                | "su"
                | "bash"
                | "zsh"
                | "fish"
                | "sh"
                | "dash"
                | "nu"
                | "tmux"
                | "tmux: server"
                | "screen"
                | "explorer.exe"
        )
}

fn pretty_id(id: &str) -> String {
    id.rsplit('.').next().unwrap_or(id).to_string()
}

/// An app's identity: stable key + display name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AppId {
    pub key: String,
    pub name: String,
}

/// Assign every process to an app.
pub fn assign(procs: &[Proc], desk: &DesktopIndex) -> HashMap<u32, AppId> {
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut out = HashMap::with_capacity(procs.len());
    for p in procs {
        let id = match p.cgroup.as_deref().map(origin).unwrap_or(Origin::Tree) {
            Origin::App(c) => {
                let hit = c.iter().find_map(|id| desk.by_id(id).map(|n| (id, n)));
                match hit {
                    Some((id, n)) => AppId {
                        key: format!("app:{id}"),
                        name: n.to_string(),
                    },
                    None => {
                        let id = c.last().cloned().unwrap_or_default();
                        AppId {
                            key: format!("app:{id}"),
                            name: pretty_id(&id),
                        }
                    }
                }
            }
            Origin::Service(s) => AppId {
                key: format!("svc:{s}"),
                name: s,
            },
            Origin::Tree => tree_id(p, &by_pid, desk),
        };
        out.insert(p.pid, id);
    }
    out
}

fn tree_id(p: &Proc, by_pid: &HashMap<u32, &Proc>, desk: &DesktopIndex) -> AppId {
    // Linux kernel threads: kthreadd (2) and its children, no exe.
    if p.exe.is_none() && (p.pid == 2 || p.ppid == Some(2)) {
        return AppId {
            key: "kernel".into(),
            name: "kernel".into(),
        };
    }
    let mut cur = p;
    for _ in 0..64 {
        let Some(parent) = cur.ppid.and_then(|pp| by_pid.get(&pp)) else {
            break;
        };
        if is_boundary(parent) || parent.cgroup != p.cgroup {
            break;
        }
        cur = parent;
    }
    let k = exe_key(cur);
    AppId {
        name: desk.by_exec(&k).unwrap_or(&k).to_string(),
        key: format!("exe:{k}"),
    }
}

/// Per-app totals for one sample.
#[derive(Clone, Debug, Default)]
pub struct App {
    pub key: String,
    pub name: String,
    pub pids: Vec<u32>,
    pub cpu: f32,
    pub rss: u64,
    pub io: u64,
}

pub fn aggregate(procs: &[Proc], ids: &HashMap<u32, AppId>) -> Vec<App> {
    let mut m: HashMap<&str, App> = HashMap::new();
    for p in procs {
        let Some(id) = ids.get(&p.pid) else { continue };
        let a = m.entry(&id.key).or_insert_with(|| App {
            key: id.key.clone(),
            name: id.name.clone(),
            ..Default::default()
        });
        a.pids.push(p.pid);
        a.cpu += p.cpu;
        a.rss += p.rss;
        a.io += p.io;
    }
    let mut v: Vec<App> = m.into_values().collect();
    for a in &mut v {
        a.pids.sort_unstable();
    }
    v
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Cpu,
    Mem,
    Io,
}

impl Sort {
    pub fn label(self) -> &'static str {
        match self {
            Sort::Cpu => "cpu",
            Sort::Mem => "mem",
            Sort::Io => "io",
        }
    }
}

pub fn sort(v: &mut [App], by: Sort) {
    v.sort_by(|a, b| {
        let o = match by {
            Sort::Cpu => b.cpu.total_cmp(&a.cpu).then(b.rss.cmp(&a.rss)),
            Sort::Mem => b.rss.cmp(&a.rss),
            Sort::Io => b.io.cmp(&a.io).then(b.cpu.total_cmp(&a.cpu)),
        };
        o.then_with(|| a.name.cmp(&b.name))
    });
}

/// `Pss:` from `/proc/<pid>/smaps_rollup`, in bytes.
pub fn parse_pss(smaps_rollup: &str) -> Option<u64> {
    let l = smaps_rollup.lines().find(|l| l.starts_with("Pss:"))?;
    let kb: u64 = l.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UA: &str = "/user.slice/user-1000.slice/user@1000.service/app.slice/";

    fn app(c: &[&str]) -> Origin {
        Origin::App(c.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn cgroup_path_takes_v2_line() {
        let c = "12:pids:/x\n0::/user.slice/app-foo-1.scope\n";
        assert_eq!(
            cgroup_path(c).as_deref(),
            Some("/user.slice/app-foo-1.scope")
        );
        assert_eq!(cgroup_path("1:cpu:/\n"), None);
    }

    #[test]
    fn origin_gnome_kde_uwsm_flatpak_snap() {
        assert_eq!(
            origin(&format!("{UA}app-gnome-org.gnome.Nautilus-4242.scope")),
            app(&["gnome-org.gnome.Nautilus", "org.gnome.Nautilus"])
        );
        assert_eq!(
            origin(&format!("{UA}app-gnome-google\\x2dchrome-9113.scope")),
            app(&["gnome-google-chrome", "google-chrome"])
        );
        assert_eq!(
            origin(&format!("{UA}app-org.kde.dolphin@0b0c7a1e2f.service")),
            app(&["org.kde.dolphin"])
        );
        assert_eq!(
            origin(&format!("{UA}app-Hyprland-kitty@a1b2c3.service")),
            app(&["Hyprland-kitty", "kitty"])
        );
        assert_eq!(
            origin(&format!("{UA}app-flatpak-org.mozilla.firefox-12345.scope")),
            app(&["flatpak-org.mozilla.firefox", "org.mozilla.firefox"])
        );
        assert_eq!(
            origin(
                "/user.slice/user-1000.slice/user@1000.service/app.slice/snap.firefox.firefox-1f2e.scope"
            ),
            app(&["firefox"])
        );
        assert_eq!(
            origin(&format!(
                "{UA}app-dbus\\x2d:1.2\\x2dorg.gnome.Calculator.SearchProvider@0.service"
            )),
            app(&["org.gnome.Calculator.SearchProvider"])
        );
    }

    #[test]
    fn origin_services_sessions_root() {
        assert_eq!(
            origin("/system.slice/sshd.service"),
            Origin::Service("sshd".into())
        );
        assert_eq!(
            origin(&format!("{UA}pipewire.service")),
            Origin::Service("pipewire".into())
        );
        assert_eq!(
            origin(
                "/user.slice/user-1000.slice/user@1000.service/session.slice/wayland-wm@Hyprland.service"
            ),
            Origin::Service("wayland-wm".into())
        );
        assert_eq!(
            origin("/user.slice/user-1000.slice/user@1000.service/init.scope"),
            Origin::Service("systemd".into())
        );
        assert_eq!(
            origin("/user.slice/user-1000.slice/session-3.scope"),
            Origin::Tree
        );
        assert_eq!(origin("/"), Origin::Tree);
    }

    const FIREFOX: &str = "[Desktop Entry]\nName=Firefox\nName[de]=Feuerfuchs\nExec=env MOZ_X=1 /usr/lib/firefox/firefox %u\n\n[Desktop Action new-window]\nName=New Window\nExec=firefox --new-window\n";

    #[test]
    fn desktop_parse_and_lookup() {
        assert_eq!(
            parse_desktop(FIREFOX),
            Some(("Firefox".into(), Some("firefox".into())))
        );
        assert_eq!(
            parse_desktop("[Desktop Entry]\nName=X\nHidden=true\n"),
            None
        );
        assert_eq!(
            parse_desktop("[Desktop Entry]\nName=Zoom\nExec=/usr/bin/flatpak run us.zoom.Zoom\n"),
            Some(("Zoom".into(), None))
        );
        let mut d = DesktopIndex::default();
        d.add("org.mozilla.firefox", FIREFOX);
        d.add(
            "org.gnome.Nautilus",
            "[Desktop Entry]\nName=Files\nExec=nautilus --new-window %U\n",
        );
        assert_eq!(d.by_id("org.mozilla.firefox"), Some("Firefox"));
        assert_eq!(d.by_id("ORG.GNOME.NAUTILUS"), Some("Files"));
        assert_eq!(d.by_exec("firefox"), Some("Firefox"));
        assert_eq!(d.by_id("nope"), None);
    }

    fn p(pid: u32, ppid: u32, exe: &str, cg: &str) -> Proc {
        Proc {
            pid,
            ppid: Some(ppid),
            name: exe.rsplit('/').next().unwrap().chars().take(15).collect(),
            exe: (!exe.is_empty()).then(|| exe.to_string()),
            cgroup: (!cg.is_empty()).then(|| cg.to_string()),
            cpu: 1.0,
            rss: 100,
            io: 10,
        }
    }

    #[test]
    fn exe_key_bundle_basename_name() {
        let mac = p(
            9,
            1,
            "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)",
            "",
        );
        assert_eq!(exe_key(&mac), "Google Chrome");
        assert_eq!(exe_key(&p(9, 1, "/usr/bin/kitty (deleted)", "")), "kitty");
        let mut anon = p(9, 1, "", "");
        anon.name = "Web Content".into();
        assert_eq!(exe_key(&anon), "Web Content");
    }

    #[test]
    fn assign_cgroup_and_tree_and_aggregate() {
        let mut d = DesktopIndex::default();
        d.add("org.mozilla.firefox", FIREFOX);
        let ff = format!("{UA}app-flatpak-org.mozilla.firefox-77.scope");
        let sess = "/user.slice/user-1000.slice/session-2.scope";
        let procs = vec![
            p(1, 0, "/usr/lib/systemd/systemd", "/init.scope"),
            p(2, 0, "", "/"),
            p(3, 2, "", "/"),
            p(10, 1, "/app/lib/firefox/firefox", &ff),
            p(11, 10, "/app/lib/firefox/firefox", &ff),
            p(12, 10, "/app/lib/firefox/crashreporter", &ff),
            p(20, 1, "/usr/bin/login", sess),
            p(21, 20, "/usr/bin/bash", sess),
            p(22, 21, "/opt/brave/brave", sess),
            p(23, 22, "/opt/brave/chrome_crashpad_handler", sess),
            p(24, 22, "/opt/brave/brave", sess),
            p(30, 1, "/usr/sbin/sshd", "/system.slice/sshd.service"),
            p(40, 21, "/usr/lib/firefox/firefox", sess),
        ];
        let ids = assign(&procs, &d);
        let key = |pid| ids[&pid].key.as_str();
        assert_eq!(key(10), "app:org.mozilla.firefox");
        assert_eq!(ids[&12].name, "Firefox");
        assert_eq!(key(2), "kernel");
        assert_eq!(key(3), "kernel");
        assert_eq!(key(1), "svc:systemd");
        assert_eq!(key(23), "exe:brave");
        assert_eq!(key(24), "exe:brave");
        assert_eq!(key(21), "exe:bash");
        assert_eq!(key(20), "exe:login");
        assert_eq!(key(30), "svc:sshd");
        // Tree-grouped exe found in a desktop Exec line gets its Name.
        assert_eq!(ids[&40].name, "Firefox");
        assert_eq!(key(40), "exe:firefox");

        let mut apps = aggregate(&procs, &ids);
        assert_eq!(apps.len(), 8);
        let ffa = apps
            .iter()
            .find(|a| a.key == "app:org.mozilla.firefox")
            .unwrap();
        assert_eq!(
            (ffa.pids.clone(), ffa.cpu, ffa.rss, ffa.io),
            (vec![10, 11, 12], 3.0, 300, 30)
        );
        apps.iter_mut().find(|a| a.key == "svc:sshd").unwrap().rss = 10_000;
        sort(&mut apps, Sort::Mem);
        assert_eq!(apps[0].key, "svc:sshd");
        sort(&mut apps, Sort::Cpu);
        assert_eq!(apps[0].cpu, 3.0);
    }

    #[test]
    fn unknown_app_falls_back_to_id_tail() {
        let procs = vec![p(
            5,
            1,
            "/usr/bin/foo",
            &format!("{UA}app-gnome-com.example.Foo-12.scope"),
        )];
        let ids = assign(&procs, &DesktopIndex::default());
        assert_eq!(ids[&5].key, "app:com.example.Foo");
        assert_eq!(ids[&5].name, "Foo");
    }

    #[test]
    fn pss_parse() {
        assert_eq!(
            parse_pss("Rss: 10 kB\nPss:   2048 kB\n"),
            Some(2 * 1024 * 1024)
        );
        assert_eq!(parse_pss("Rss: 10 kB\n"), None);
    }
}
