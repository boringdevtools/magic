//! `magic config` with real git: two computers and a bare repository between them.

use crate::common::{code, err, out};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

struct Net {
    tmp: TempDir,
}

/// One computer: a home directory.
struct Pc {
    home: PathBuf,
    path: String,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", err(&o));
    out(&o)
}

impl Net {
    fn new() -> Net {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("bin")).unwrap();
        git(
            tmp.path(),
            &["init", "-q", "--bare", "-b", "main", "server.git"],
        );
        Net { tmp }
    }

    fn server(&self) -> String {
        self.tmp.path().join("server.git").display().to_string()
    }

    /// A program that is first on PATH.
    fn fake(&self, name: &str, body: &str) {
        let p = self.tmp.path().join("bin").join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn pc(&self, name: &str) -> Pc {
        let home = self.tmp.path().join(name);
        fs::create_dir_all(&home).unwrap();
        let path = format!("{}/bin:/usr/bin:/bin", self.tmp.path().display());
        Pc { home, path }
    }

    fn show(&self, file: &str) -> String {
        git(
            Path::new(&self.server()),
            &["show", &format!("main:{file}")],
        )
    }

    fn files(&self) -> Vec<String> {
        let list = git(
            Path::new(&self.server()),
            &["ls-tree", "-r", "--name-only", "main"],
        );
        list.lines().map(str::to_owned).collect()
    }
}

impl Pc {
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_magic"))
            .arg("config")
            .args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", &self.path)
            .current_dir(&self.home)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert_eq!(code(&o), 0, "{args:?}: {}{}", out(&o), err(&o));
        out(&o)
    }

    fn init(&self, net: &Net, more: &[&str]) -> Output {
        let server = net.server();
        self.run(&[&["init", server.as_str(), "--no-watch"], more].concat())
    }

    fn write(&self, file: &str, text: &str) {
        let p = self.home.join(file);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.home.join(file)).unwrap_or_else(|_| "(none)".into())
    }

    /// The files that a sync copied away before it replaced them.
    fn saved(&self, name: &str) -> Option<String> {
        let dir = self.home.join(".local/state/magic/config");
        fs::read_dir(dir).unwrap().flatten().find_map(|e| {
            e.file_name()
                .to_str()?
                .starts_with("before-")
                .then_some(())?;
            fs::read_to_string(e.path().join(name)).ok()
        })
    }
}

const COSPACE: &str = ".config/cospace/cospace.toml";
const PROFILES: &str = ".config/cospace/profiles.toml";

/// Two computers in step, with two files of cospace.
fn pair(net: &Net) -> (Pc, Pc) {
    let (a, b) = (net.pc("a"), net.pc("b"));
    a.write(COSPACE, "one = 1\n\n\n\n\n\ntwo = 2\n");
    a.write(PROFILES, "p = 1\n");
    assert_eq!(code(&a.init(net, &[])), 0);
    assert_eq!(code(&b.init(net, &[])), 0);
    assert_eq!(b.read(PROFILES), "p = 1\n");
    (a, b)
}

#[test]
fn a_new_repository_gets_the_settings_but_no_secrets() {
    let net = Net::new();
    let a = net.pc("a");
    a.write(COSPACE, "a = 1\n");
    a.write(".config/cospace/theme.toml", "x = 1\n");
    a.write(".config/cospace/cospace.toml.new", "x = 1\n");
    a.write(".config/cospace/panel/vpn", "#!/bin/sh\n");
    let vpn = a.home.join(".config/cospace/panel/vpn");
    fs::set_permissions(vpn, fs::Permissions::from_mode(0o755)).unwrap();
    a.write(".config/magic/claude.toml", "a = 1\n");
    a.write(
        ".config/magic/drop.toml",
        "token = \"abcdefghij0123456789\"\n",
    );
    a.write(".config/magic/slack/token", "short\n");
    a.write(".config/eee/favorites", "a/b\n");
    a.write(".config/eee/history", "x\n");
    a.write(".config/other/x", "x\n");
    let o = a.init(&net, &[]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        out(&o).contains("left out ~/.config/magic/drop.toml: looks like"),
        "{}",
        out(&o)
    );
    assert_eq!(
        net.files(),
        [
            "README.md",
            "config/cospace/cospace.toml",
            "config/cospace/panel/vpn",
            "config/eee/favorites",
            "config/magic/claude.toml",
            "magic-config.toml",
        ]
    );
    assert_eq!(a.ok(&["sync"]).lines().last(), Some("in step"));
    let b = net.pc("b");
    assert_eq!(code(&b.init(&net, &[])), 0);
    let mode = fs::metadata(b.home.join(".config/cospace/panel/vpn")).unwrap();
    assert_eq!(mode.permissions().mode() & 0o100, 0o100);
    let again = a.init(&net, &[]);
    assert!(code(&again) == 1 && err(&again).contains("already set up"));
}

#[test]
fn changes_and_deletions_travel_both_ways() {
    let net = Net::new();
    let (a, b) = pair(&net);
    a.write(COSPACE, "one = 10\n\n\n\n\n\ntwo = 2\n");
    b.write(COSPACE, "one = 1\n\n\n\n\n\ntwo = 20\n");
    a.ok(&["sync"]);
    b.ok(&["sync"]);
    a.ok(&["sync"]);
    for pc in [&a, &b] {
        assert_eq!(pc.read(COSPACE), "one = 10\n\n\n\n\n\ntwo = 20\n");
    }
    fs::remove_file(a.home.join(PROFILES)).unwrap();
    a.ok(&["sync"]);
    b.ok(&["sync"]);
    assert_eq!(b.read(PROFILES), "(none)");
}

#[test]
fn a_conflict_writes_nothing_until_you_choose() {
    for (side, wins) in [("computer", "b"), ("repo", "a")] {
        let net = Net::new();
        let (a, b) = pair(&net);
        a.write(PROFILES, "p = \"a\"\n");
        b.write(PROFILES, "p = \"b\"\n");
        a.ok(&["sync"]);
        let o = b.run(&["sync"]);
        assert_eq!(code(&o), 4, "{}", err(&o));
        assert!(err(&o).contains("~/.config/cospace/profiles.toml"));
        assert_eq!(b.read(PROFILES), "p = \"b\"\n");
        b.ok(&["sync", "--use", side]);
        a.ok(&["sync"]);
        for pc in [&a, &b] {
            assert_eq!(pc.read(PROFILES), format!("p = \"{wins}\"\n"));
        }
    }
}

#[test]
fn deleted_here_and_changed_there_is_a_conflict() {
    for (side, end) in [("computer", "(none)"), ("repo", "p = 2\n")] {
        let net = Net::new();
        let (a, b) = pair(&net);
        a.write(PROFILES, "p = 2\n");
        a.ok(&["sync"]);
        fs::remove_file(b.home.join(PROFILES)).unwrap();
        assert_eq!(code(&b.run(&["sync"])), 4);
        b.ok(&["sync", "--use", side]);
        assert_eq!(b.read(PROFILES), end);
    }
}

#[test]
fn a_merge_that_is_no_toml_any_more_is_a_conflict() {
    let net = Net::new();
    let (a, b) = pair(&net);
    // git puts both together without a word, but a key may be there only once.
    a.write(COSPACE, "new = 1\none = 1\n\n\n\n\n\ntwo = 2\n");
    b.write(COSPACE, "one = 1\n\n\n\n\n\ntwo = 2\nnew = 2\n");
    a.ok(&["sync"]);
    assert_eq!(code(&b.run(&["sync"])), 4);
    b.ok(&["sync", "--use", "repo"]);
    assert_eq!(b.read(COSPACE), a.read(COSPACE));
}

#[test]
fn an_empty_home_does_not_empty_the_repository() {
    let net = Net::new();
    let (a, _) = pair(&net);
    for i in 0..4 {
        a.write(&format!(".config/magic/{i}.toml"), "x = 1\n");
    }
    a.ok(&["sync"]);
    fs::remove_dir_all(a.home.join(".config")).unwrap();
    let o = a.run(&["sync"]);
    assert!(code(&o) == 1 && err(&o).contains("are gone"), "{}", err(&o));
    a.ok(&["restore"]);
    assert_eq!(a.read(PROFILES), "p = 1\n");
    assert!(a.ok(&["sync"]).contains("in step"));
}

#[test]
fn a_second_computer_with_settings_has_to_choose() {
    let net = Net::new();
    let a = net.pc("a");
    a.write(COSPACE, "a = 1\n");
    a.init(&net, &[]);
    let b = net.pc("b");
    b.write(COSPACE, "b = 1\n");
    let o = b.init(&net, &[]);
    assert!(
        code(&o) == 2 && err(&o).contains("~/.config/cospace/cospace.toml"),
        "{}",
        err(&o)
    );
    assert_eq!(code(&b.init(&net, &["--use", "repo"])), 0);
    assert_eq!(b.read(COSPACE), "a = 1\n");
    assert_eq!(
        b.saved("config/cospace/cospace.toml").as_deref(),
        Some("b = 1\n")
    );

    let c = net.pc("c");
    c.write(COSPACE, "c = 1\n");
    assert_eq!(code(&c.init(&net, &["--use", "computer"])), 0);
    assert_eq!(net.show("config/cospace/cospace.toml"), "c = 1\n");
}

#[test]
fn add_and_remove() {
    let net = Net::new();
    let (a, b) = pair(&net);
    a.write(".zshrc", "a\n");
    b.write(".zshrc", "b\n");
    a.ok(&["add", ".zshrc"]);
    assert_eq!(net.show("home/.zshrc"), "a\n");
    // b's own was never in the repository: it is copied away first.
    b.ok(&["sync"]);
    assert_eq!(b.read(".zshrc"), "a\n");
    assert_eq!(b.saved("home/.zshrc").as_deref(), Some("b\n"));

    a.ok(&[
        "remove",
        "~/.config/cospace/profiles.toml"
            .replace('~', a.home.to_str().unwrap())
            .as_str(),
        ".zshrc",
    ]);
    b.ok(&["sync"]);
    assert!(
        !net.files()
            .iter()
            .any(|f| f.ends_with("profiles.toml") || f.ends_with(".zshrc"))
    );
    for pc in [&a, &b] {
        assert_eq!(
            (pc.read(PROFILES), pc.read(".zshrc")),
            ("p = 1\n".into(), "a\n".into())
        );
    }

    fs::create_dir(a.home.join(".ssh")).unwrap();
    for no in [".ssh", "/etc/hosts", "nothing", "."] {
        assert_eq!(code(&a.run(&["add", no])), 2, "{no}");
    }
}

#[test]
fn a_file_with_a_secret_is_neither_sent_nor_replaced() {
    let net = Net::new();
    let (a, b) = pair(&net);
    let secret = "token = \"abcdefghij0123456789\"\n";
    a.write(PROFILES, secret);
    a.ok(&["sync"]);
    assert_eq!(net.show("config/cospace/profiles.toml"), "p = 1\n");
    b.write(PROFILES, "p = 3\n");
    b.ok(&["sync"]);
    a.ok(&["sync"]);
    assert_eq!(a.read(PROFILES), secret);
    a.write(".config/magic/x.toml", secret);
    a.ok(&["allow", ".config/magic/x.toml"]);
    assert_eq!(net.show("config/magic/x.toml"), secret);
}

#[test]
fn a_large_picture_goes_along_and_other_large_files_do_not() {
    let net = Net::new();
    let (a, b) = pair(&net);
    let large = |name: &str, head: &[u8], mib: u64| {
        a.write(name, "");
        let mut file = fs::File::create(a.home.join(name)).unwrap();
        std::io::Write::write_all(&mut file, head).unwrap();
        file.set_len(mib << 20).unwrap();
    };
    large(".config/cospace/lock.png", b"\x89PNG\r\n\x1a\n", 6);
    large(".config/cospace/wall.jpg", b"\xff\xd8\xff\xe0", 6);
    large(".config/cospace/huge.jpg", b"\xff\xd8\xff\xe0", 51);
    large(".config/cospace/cache.png", b"SQLite format 3\0", 6);
    a.ok(&["sync"]);
    let status = a.ok(&["status"]);
    let left: Vec<_> = status.lines().filter(|l| l.contains("left out")).collect();
    assert_eq!(left.len(), 2, "{status}");
    assert!(left[0].ends_with("cache.png: larger than 5 MiB"));
    assert!(left[1].ends_with("huge.jpg: a picture larger than 50 MiB"));
    b.ok(&["sync"]);
    for name in ["lock.png", "wall.jpg"] {
        let name = format!(".config/cospace/{name}");
        let read = |pc: &Pc| fs::read(pc.home.join(&name)).unwrap();
        assert!(read(&a) == read(&b), "{name}");
    }
    assert!(!b.home.join(".config/cospace/huge.jpg").exists());
}

#[test]
fn pictures_that_the_config_names_come_along() {
    let net = Net::new();
    let (a, b) = pair(&net);
    let picture = |name: &str, more: &str| {
        a.write(name, "");
        let bytes = [b"\x89PNG\r\n\x1a\n", more.as_bytes()].concat();
        fs::write(a.home.join(name), bytes).unwrap();
    };
    picture("Pictures/Büro 1.PNG", "one");
    picture("Pictures/wide.png", "two");
    picture(".config/cospace/lock.png", "three");
    a.write("Pictures/notes.png", "no picture");
    a.write("bin/run.sh", "#!/bin/sh\n");
    let home = a.home.display();
    let text = format!(
        "# mine\n[[profile]]\nname = \"work\"\nwallpaper = [\"~/Pictures/Büro 1.PNG\", '{home}/Pictures/wide.png'] # two\n\n\
         [[profile]]\nname = \"home\"\nwallpaper = \"{home}/.config/cospace/lock.png\"\n\n\
         [[profile]]\nname = \"x\"\nwallpaper = \"~/Pictures/notes.png\"\n"
    );
    a.write(PROFILES, &text);
    let chosen = format!("theme = \"nord\"\nwallpaper = \"{home}/Pictures/wide.png\"\n");
    a.write(".config/cospace/chosen.toml", &chosen);
    a.write(COSPACE, "k = \"spawn ~/bin/run.sh --now\"\n");

    let said = a.ok(&["sync"]);
    assert!(
        said.contains("copied   ~/Pictures/Büro 1.PNG to ~/.config/cospace/wallpapers/work/1.png"),
        "{said}"
    );
    let new = "# mine\n[[profile]]\nname = \"work\"\nwallpaper = [\"~/.config/cospace/wallpapers/work/1.png\", \
               \"~/.config/cospace/wallpapers/work/2.png\"] # two\n\n\
               [[profile]]\nname = \"home\"\nwallpaper = \"~/.config/cospace/lock.png\"\n\n\
               [[profile]]\nname = \"x\"\nwallpaper = \"~/Pictures/notes.png\"\n";
    assert_eq!(a.read(PROFILES), new);
    // cospace takes this one relative to its folder only.
    assert_eq!(
        a.read(".config/cospace/chosen.toml"),
        "theme = \"nord\"\nwallpaper = \"wallpapers/desktop/1.png\"\n"
    );
    assert!(a.home.join("Pictures/wide.png").exists());
    assert_eq!(a.ok(&["sync"]), "in step\n");
    let status = a.ok(&["status"]);
    assert!(status.contains("magic config add ~/bin/run.sh"), "{status}");

    b.ok(&["sync"]);
    assert_eq!(b.read(PROFILES), new);
    for n in ["work/1.png", "work/2.png", "desktop/1.png"] {
        let file = format!(".config/cospace/wallpapers/{n}");
        let read = |pc: &Pc| fs::read(pc.home.join(&file)).unwrap();
        assert_eq!(read(&a), read(&b), "{n}");
    }
    let status = b.ok(&["status"]);
    assert!(
        status.contains("notes.png: ~/.config/cospace/profiles.toml names it, but it is not here")
    );
}

#[test]
fn a_link_stays_a_link() {
    let net = Net::new();
    let (a, b) = pair(&net);
    fs::rename(b.home.join(PROFILES), b.home.join("mine")).unwrap();
    symlink(b.home.join("mine"), b.home.join(PROFILES)).unwrap();
    a.write(PROFILES, "p = 2\n");
    a.ok(&["sync"]);
    b.ok(&["sync"]);
    assert!(b.home.join(PROFILES).is_symlink());
    assert_eq!(b.read("mine"), "p = 2\n");
}

#[test]
fn offline_it_is_kept_and_sent_later() {
    let net = Net::new();
    let (a, _) = pair(&net);
    let (here, away) = (
        net.tmp.path().join("server.git"),
        net.tmp.path().join("away"),
    );
    fs::rename(&here, &away).unwrap();
    a.write(PROFILES, "p = 2\n");
    let o = a.run(&["sync"]);
    assert!(
        code(&o) == 1 && err(&o).contains("on this computer only"),
        "{}",
        err(&o)
    );
    assert!(a.ok(&["status"]).contains("not sent"));
    fs::rename(&away, &here).unwrap();
    a.ok(&["sync"]);
    assert_eq!(net.show("config/cospace/profiles.toml"), "p = 2\n");
}

/// The process ended after the merge, with only one of two files written.
#[test]
fn an_interrupted_sync_does_not_undo_the_others_changes() {
    let net = Net::new();
    let (a, b) = pair(&net);
    a.write(PROFILES, "p = 2\n");
    a.write(COSPACE, "one = 5\n");
    a.ok(&["sync"]);
    let clone = b.home.join(".local/share/magic/config");
    let before = git(&clone, &["rev-parse", "HEAD"]);
    git(&clone, &["pull", "-q"]);
    fs::write(clone.join(".git/magic-applying"), before).unwrap();
    b.write(PROFILES, "p = 2\n");
    b.ok(&["sync"]);
    for pc in [&a, &b] {
        pc.ok(&["sync"]);
        assert_eq!(
            (pc.read(PROFILES), pc.read(COSPACE)),
            ("p = 2\n".into(), "one = 5\n".into())
        );
    }
}

#[test]
fn cospace_takes_over_what_came_from_elsewhere() {
    let net = Net::new();
    let (a, b) = pair(&net);
    net.fake("cospace", "echo \"$@\" >> \"$HOME/asked\"");
    a.write(PROFILES, "p = 2\n");
    a.ok(&["sync"]);
    b.ok(&["sync"]);
    assert_eq!(
        (a.read("asked"), b.read("asked")),
        ("(none)".into(), "ctl reload\n".into())
    );
}

/// `gh` that knows one repository, `me/there`, with the visibility in `$HOME/visibility`.
const GH: &str = r#"echo "$@" >> "$HOME/gh"
case "$*" in
  "api user "*) echo me ;;
  "api repos/me/there "*) cat "$HOME/visibility" ;;
  "api repos/"*) echo "gh: Not Found (HTTP 404)" >&2; exit 1 ;;
  "repo create "*) ;;
  *) exit 1 ;;
esac"#;

#[test]
fn only_a_private_repository() {
    let net = Net::new();
    net.fake("gh", GH);
    let a = net.pc("a");
    a.write(COSPACE, "a = 1\n");
    for what in ["public", "internal"] {
        a.write("visibility", what);
        let o = a.run(&["init", "there", "--no-watch"]);
        assert!(
            code(&o) == 1 && err(&o).contains(&format!("me/there is {what}")),
            "{}",
            err(&o)
        );
    }
    // Not created without a yes.
    let o = a.run(&["init", "--no-watch"]);
    assert!(
        code(&o) == 2 && err(&o).contains("me/my-config does not exist"),
        "{}",
        err(&o)
    );
    assert!(!a.read("gh").contains("create"));
    assert_eq!(code(&a.run(&["init", "a b"])), 2);
    // GitHub is the local server here.
    let config = format!(
        "[url \"{}\"]\n insteadOf = https://github.com/me/my-config.git\n",
        net.server()
    );
    a.write(".gitconfig", &config);
    a.ok(&["init", "--yes", "--no-watch"]);
    assert!(a.read("gh").contains("repo create me/my-config --private"));
    assert!(
        net.show("README.md")
            .contains("magic config init me/my-config --use repo")
    );
}

#[test]
fn watch_sends_a_change() {
    if Command::new("inotifywait").arg("--help").output().is_err() {
        eprintln!("skipped: no inotifywait");
        return;
    }
    let net = Net::new();
    let (a, _) = pair(&net);
    let mut child = Command::new(env!("CARGO_BIN_EXE_magic"))
        .args(["config", "watch"])
        .env_clear()
        .env("HOME", &a.home)
        .env("PATH", &a.path)
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(2));
    a.write(PROFILES, "p = 7\n");
    let sent = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        net.show("config/cospace/profiles.toml") == "p = 7\n"
    });
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(sent);
}
