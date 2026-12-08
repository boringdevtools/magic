//! End to end: real shells with the `magic init` wrapper, leak scans, crash cleanup.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::common::*;

const PASS: &str = "correct horse test only";

/// True when `sh` runs; with `MAGIC_REQUIRE_SHELLS=1` a missing shell fails the test.
fn have(sh: &str) -> bool {
    let ok = Command::new(sh)
        .args(["-c", ":"])
        .status()
        .is_ok_and(|s| s.success());
    assert!(
        ok || std::env::var("MAGIC_REQUIRE_SHELLS").as_deref() != Ok("1"),
        "{sh} is required (MAGIC_REQUIRE_SHELLS=1) but missing"
    );
    ok
}

/// A dir with a `magic` symlink to the test binary.
fn bin_dir(w: &World) -> PathBuf {
    let d = w.tmp.path().join("bin");
    fs::create_dir_all(&d).unwrap();
    let l = d.join("magic");
    if !l.exists() {
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_magic"), &l).unwrap();
    }
    d
}

/// Scans `/proc/*/cmdline` of one process group while it runs.
struct Sampler {
    stop: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<Vec<String>>,
}

impl Sampler {
    fn start(pgid: i32) -> Sampler {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::spawn(move || {
            let mut hits = vec![];
            loop {
                let last = flag.load(Ordering::Relaxed);
                if let Ok(rd) = fs::read_dir("/proc") {
                    for e in rd.flatten() {
                        let p = e.path();
                        let Ok(stat) = fs::read_to_string(p.join("stat")) else {
                            continue;
                        };
                        let Some(rest) = stat.rsplit(") ").next() else {
                            continue;
                        };
                        // fields after the name: state ppid pgrp ...
                        let pg: i32 = rest
                            .split(' ')
                            .nth(2)
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(-1);
                        if pg != pgid {
                            continue;
                        }
                        if let Ok(c) = fs::read(p.join("cmdline")) {
                            let t = String::from_utf8_lossy(&c).replace('\0', " ");
                            if t.contains(MARKER) || t.contains("EEK1") {
                                hits.push(t);
                            }
                        }
                    }
                }
                if last {
                    return hits;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        Sampler { stop, handle }
    }

    fn finish(self) -> Vec<String> {
        self.stop.store(true, Ordering::Relaxed);
        self.handle.join().unwrap()
    }
}

/// Runs `script` in the real shell `sh` (own process group, sampled); returns the output.
fn session(w: &World, sh: &str, script: &str, key_file: bool) -> Output {
    let f = w.tmp.path().join(format!("session.{sh}"));
    fs::write(&f, script).unwrap();
    let path = format!(
        "{}:{}",
        bin_dir(w).display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut c = Command::new(sh);
    c.arg(&f)
        .env_clear()
        .env("PATH", path)
        .env("HOME", w.home())
        .env("XDG_DATA_HOME", w.data())
        .env("XDG_CONFIG_HOME", w.home().join(".config"))
        .env("XDG_RUNTIME_DIR", w.runtime())
        .env("MAGIC_EE_NO_KEYRING", "1")
        .env("MAGIC_EE_NO_CACHE", "1")
        .env("MAGIC_EE_NO_TTY", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    if key_file {
        c.env("MAGIC_EE_KEY_FILE", w.key_file());
    }
    let child = c.spawn().unwrap();
    let sampler = cfg!(target_os = "linux").then(|| Sampler::start(child.id() as i32));
    let o = child.wait_with_output().unwrap();
    if let Some(s) = sampler {
        let hits = s.finish();
        assert!(hits.is_empty(), "secret in a command line: {hits:?}");
    }
    o
}

/// `@key=value` lines of the session's stdout.
fn kv(o: &Output, key: &str) -> String {
    let pre = format!("@{key}=");
    out(o)
        .lines()
        .find_map(|l| l.strip_prefix(&pre).map(str::to_string))
        .unwrap_or_else(|| panic!("no @{key} in {}\nstderr: {}", out(o), err(o)))
}

/// Files below `dir` holding the marker, except those below one of `skip`.
fn marker_hits(dir: &Path, skip: &[PathBuf]) -> Vec<PathBuf> {
    let mut hits = vec![];
    let Ok(rd) = fs::read_dir(dir) else {
        return hits;
    };
    for e in rd.flatten() {
        let p = e.path();
        if skip.contains(&p) {
            continue;
        }
        if p.is_dir() {
            hits.extend(marker_hits(&p, skip));
        } else if fs::read(&p)
            .is_ok_and(|b| b.windows(MARKER.len()).any(|x| x == MARKER.as_bytes()))
        {
            hits.push(p);
        }
    }
    hits
}

fn no_leaks(w: &World, o: &Output) {
    no_leaks_except(w, o, &[]);
}

fn no_leaks_except(w: &World, o: &Output, skip: &[PathBuf]) {
    let e = err(o);
    assert!(!e.contains(MARKER), "marker on stderr: {e}");
    assert!(!e.contains("EEK1"), "key on stderr: {e}");
    assert!(!out(o).contains("EEK1"), "key on stdout: {}", out(o));
    let hits = marker_hits(w.tmp.path(), skip);
    assert!(hits.is_empty(), "plaintext marker found in {hits:?}");
}

/// The shell text of the main session; `D` = world dir, `S` = store dir.
fn main_script(sh: &str, d: &Path, s: &Path) -> String {
    if sh == "fish" {
        format!(
            r#"magic init fish | source
set D '{d}'
set S '{s}'
set P '{PASS}'
set m EE_TEST_PLAINTEXT_
printf '%s\n' $P | ee key init --passphrase-stdin --no-keyring
echo "@init=$status"
printf '%s\n' $P | ee key export --out $D/k1 --passphrase-stdin
echo "@export=$status"
set -gx MAGIC_EE_KEY_FILE $D/k1
printf 'export A=%sMARKER_v1\n' $m | ee new prod --from -
echo "@new=$status"
set -g A gone
set fish_trace 1
ee prod
set s $status
set -e fish_trace
echo "@use=$s"
echo "@A1=$A"
set -e MAGIC_EE_KEY_FILE
printf '%s\n' $P | ee key rotate --passphrase-stdin
echo "@rotate=$status"
printf '%s\n' $P | ee key export --out $D/k2 --passphrase-stdin
set -gx MAGIC_EE_KEY_FILE $D/k2
set -g A gone
set fish_trace 1
ee prod
set s $status
set -e fish_trace
echo "@use2=$s"
echo "@A2=$A"
set size (wc -c < $S/prod.age)
head -c (math $size - 1) $S/prod.age > $S/bad.age
set last (tail -c1 $S/prod.age | od -An -tu1 | string trim)
if test "$last" = 0
    printf '\001' >> $S/bad.age
else
    printf '\000' >> $S/bad.age
end
set -g A keep
set fish_trace 1
ee bad
set s $status
set -e fish_trace
echo "@bad=$s"
echo "@A3=$A"
"#,
            d = d.display(),
            s = s.display()
        )
    } else {
        format!(
            r#"eval "$(magic init {sh})"
D='{d}'
S='{s}'
P='{PASS}'
m=EE_TEST_PLAINTEXT_
printf '%s\n' "$P" | ee key init --passphrase-stdin --no-keyring
echo "@init=$?"
printf '%s\n' "$P" | ee key export --out "$D/k1" --passphrase-stdin
echo "@export=$?"
export MAGIC_EE_KEY_FILE="$D/k1"
printf 'export A=%sMARKER_v1\n' "$m" | ee new prod --from -
echo "@new=$?"
A=gone
set -x
ee prod
s=$?
set +x
echo "@use=$s"
echo "@A1=$A"
unset MAGIC_EE_KEY_FILE
printf '%s\n' "$P" | ee key rotate --passphrase-stdin
echo "@rotate=$?"
printf '%s\n' "$P" | ee key export --out "$D/k2" --passphrase-stdin
export MAGIC_EE_KEY_FILE="$D/k2"
A=gone
set -x
ee prod
s=$?
set +x
echo "@use2=$s"
echo "@A2=$A"
size=$(wc -c < "$S/prod.age")
head -c $((size - 1)) "$S/prod.age" > "$S/bad.age"
last=$(tail -c1 "$S/prod.age" | od -An -tu1 | tr -d ' ')
if [ "$last" = 0 ]; then printf '\001' >> "$S/bad.age"; else printf '\000' >> "$S/bad.age"; fi
A=keep
set -x
ee bad
s=$?
set +x
echo "@bad=$s"
echo "@A3=$A"
"#,
            d = d.display(),
            s = s.display()
        )
    }
}

/// init, new, use, rotate, use, tampered copy; leak checks on everything.
fn e2e(sh: &str) {
    if !have(sh) {
        eprintln!("skip: {sh} not installed");
        return;
    }
    let w = World::new();
    let o = session(&w, sh, &main_script(sh, w.tmp.path(), &w.store()), false);
    for step in ["init", "export", "new", "use", "rotate", "use2"] {
        assert_eq!(kv(&o, step), "0", "{sh} {step}\nstderr: {}", err(&o));
    }
    assert_eq!(kv(&o, "A1"), format!("{MARKER}_v1"), "{sh}: {}", err(&o));
    assert_eq!(kv(&o, "A2"), format!("{MARKER}_v1"), "{sh}: {}", err(&o));
    assert_eq!(kv(&o, "bad"), "4", "{sh}: {}", err(&o));
    assert_eq!(kv(&o, "A3"), "keep");
    no_leaks(&w, &o);
}

#[test]
fn e2e_bash() {
    e2e("bash");
}

#[test]
fn e2e_zsh() {
    e2e("zsh");
}

#[test]
fn e2e_fish() {
    e2e("fish");
}

/// Traces, stderr, files and command lines hold neither plaintext nor key (all shells present).
#[test]
fn leak_scan() {
    for sh in ["bash", "zsh", "fish"] {
        if !have(sh) {
            continue;
        }
        let w = World::new();
        let o = session(&w, sh, &main_script(sh, w.tmp.path(), &w.store()), false);
        assert_eq!(kv(&o, "use2"), "0", "{sh}: {}", err(&o));
        no_leaks(&w, &o);
        // The runtime dir holds no leftover temp dirs.
        assert!(
            fs::read_dir(w.runtime())
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with("magic-ee.")),
            "{sh}"
        );
    }
}

/// Positive control: the sampler really sees a marker in a command line.
#[test]
fn sampler_detects_marker() {
    // The marker is `$0` of the shell: it sits in the command line only.
    let mut c = Command::new("sh");
    c.args(["-c", "sleep 2", MARKER]).process_group(0);
    let mut child = c.spawn().unwrap();
    let s = Sampler::start(child.id() as i32);
    std::thread::sleep(Duration::from_millis(300));
    let hits = s.finish();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!hits.is_empty(), "sampler missed the marker");
}

fn dead(pid: i32) -> bool {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(s) => s.rsplit(") ").next().is_some_and(|r| r.starts_with('Z')),
    }
}

fn temp_dirs(w: &World) -> Vec<String> {
    fs::read_dir(w.runtime())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("magic-ee."))
        .collect()
}

/// Starts `ee edit prod` with a sleeping stub editor; returns (child, editor pid).
fn start_edit(w: &World) -> (std::process::Child, i32) {
    let pidf = w.tmp.path().join("editor.pid");
    let ed = w.tmp.path().join("ed");
    fs::write(
        &ed,
        format!(
            "#!/bin/sh\nm=EE_TEST_PLAINTEXT_\nprintf '%sMARKER' \"$m\" >> \"$1\"\n\
             echo $$ > {p}.tmp; mv {p}.tmp {p}; exec sleep 30\n",
            p = pidf.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&ed, fs::Permissions::from_mode(0o755)).unwrap();
    let child = w.ee(&["edit", "prod"]).env("VISUAL", &ed).spawn().unwrap();
    let t = Instant::now();
    while !pidf.exists() {
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "editor never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let pid = fs::read_to_string(&pidf).unwrap().trim().parse().unwrap();
    (child, pid)
}

fn wait_dead(pid: i32) {
    let t = Instant::now();
    while !dead(pid) {
        assert!(t.elapsed() < Duration::from_secs(5), "editor still alive");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn crash_scan() {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;

    // SIGTERM: exit 143, runtime dir clean, editor gone.
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let (mut child, editor) = start_edit(&w);
    kill(Pid::from_raw(child.id() as i32), Signal::SIGTERM).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(143));
    wait_dead(editor);
    assert_eq!(temp_dirs(&w), Vec::<String>::new());
    w.assert_no_marker();

    // SIGKILL: the temp dir stays; the next `ee ls` wipes it.
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let (mut child, editor) = start_edit(&w);
    kill(Pid::from_raw(child.id() as i32), Signal::SIGKILL).unwrap();
    child.wait().unwrap();
    kill(Pid::from_raw(editor), Signal::SIGKILL).unwrap();
    wait_dead(editor);
    assert_eq!(temp_dirs(&w).len(), 1, "stale dir expected after SIGKILL");
    let o = w.ee(&["ls"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(temp_dirs(&w), Vec::<String>::new());
    w.assert_no_marker();
}

/// The shell text that opens each `(name, var)` through `ee`; `bin` is not shell text.
fn open_script(sh: &str, items: &[(String, String)]) -> String {
    let mut s = String::new();
    if sh == "fish" {
        s.push_str("magic init fish | source\n");
    } else {
        s.push_str(&format!("eval \"$(magic init {sh})\"\n"));
    }
    for (name, var) in items {
        let cmd = if name == "ls" {
            "ee use ls".to_string()
        } else {
            format!("ee '{name}'")
        };
        if sh == "fish" {
            s.push_str(&format!(
                "set -e {var}\n{cmd}\necho \"@st_{name}=$status\"\necho \"@{name}=${var}\"\n"
            ));
        } else {
            s.push_str(&format!(
                "unset {var}\n{cmd}\necho \"@st_{name}=$?\"\necho \"@{name}=${{{var}}}\"\n"
            ));
        }
    }
    s
}

fn migrate_every_file(sh: &str) {
    if !have(sh) {
        eprintln!("skip: {sh} not installed");
        return;
    }
    let w = World::new();
    w.seed("x", b"export V_x=old\n");
    let x_age = fs::read(w.store().join("x.age")).unwrap();
    w.plain("a", &format!("export V_a={MARKER}_a\n"));
    w.plain("b.env", &format!("export V_b={MARKER}_b\n"));
    w.plain("ls", &format!("export V_ls={MARKER}_ls\n"));
    w.plain("x", &format!("export V_xp={MARKER}_xp\n"));
    let bin: Vec<u8> = [b"export V_bin=1\n# ".as_slice(), &[0xff, 0xfe, 0x00, b'\n']].concat();
    fs::write(w.store().join("bin"), &bin).unwrap();
    // By design (`store::classify` skips dot names, `store::list` skips directories) dotfiles
    // and subdirectories are not store entries: `ee migrate` leaves them alone.
    let dot = w.store().join(".notes");
    let sub = w.store().join("sub");
    fs::create_dir(&sub).unwrap();
    let inner = sub.join("inner");
    fs::write(&dot, format!("# {MARKER}\n")).unwrap();
    fs::write(&inner, format!("export V_in={MARKER}\n")).unwrap();
    let skip = [dot.clone(), sub.clone()];

    // Plain files are listed and tagged; sourcing never rewrites them without asking.
    let o = w.ee(&["ls"]).output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    for n in ["a", "b.env", "bin", "ls"] {
        assert!(err(&o).contains(&format!("{n}  plain")), "{}", err(&o));
        assert!(
            err(&o).contains(&format!("error: plain file {n} (run ee migrate)")),
            "{}",
            err(&o)
        );
    }
    assert!(err(&o).contains("shadowed"), "{}", err(&o));
    let before = fs::read(w.store().join("a")).unwrap();
    let o = w.ee(&["a"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).starts_with("source '"), "{}", out(&o));
    assert!(err(&o).contains("not encrypted"), "{}", err(&o));
    assert!(err(&o).contains("ee migrate"), "{}", err(&o));
    assert_eq!(fs::read(w.store().join("a")).unwrap(), before);
    assert!(!w.store().join("a.age").exists());

    // The same through the real shell wrapper: warns, still plain, value visible.
    let items = [("a".to_string(), "V_a".to_string())];
    let o = session(&w, sh, &open_script(sh, &items), true);
    assert_eq!(kv(&o, "st_a"), "0", "{}", err(&o));
    assert_eq!(kv(&o, "a"), format!("{MARKER}_a"), "{}", err(&o));
    assert!(err(&o).contains("ee migrate"), "{}", err(&o));
    assert!(w.store().join("a").exists());

    // Migrate everything.
    let o = w.ee(&["migrate"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let mut stems = vec![];
    for e in fs::read_dir(w.store()).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with('.') || n == "config.json" || e.path().is_dir() {
            continue;
        }
        let stem = n
            .strip_suffix(".age")
            .unwrap_or_else(|| panic!("{n} is not encrypted"));
        assert!(
            !fs::read(e.path())
                .unwrap()
                .windows(MARKER.len())
                .any(|x| x == MARKER.as_bytes()),
            "{n} holds plaintext"
        );
        stems.push(stem.to_string());
    }
    stems.sort();
    let hits = marker_hits(w.tmp.path(), &skip);
    assert!(hits.is_empty(), "plaintext marker found in {hits:?}");
    assert_eq!(
        fs::read_to_string(&dot).unwrap(),
        format!("# {MARKER}\n"),
        "dotfile untouched"
    );
    assert!(fs::read(&inner).is_ok(), "subdirectory untouched");
    assert!(!sub.join("inner.age").exists());
    assert_eq!(fs::read(w.store().join("x.age")).unwrap(), x_age);
    let xp: Vec<_> = stems.iter().filter(|s| s.starts_with("x-plain-")).collect();
    assert_eq!(xp.len(), 1, "{stems:?}");
    assert_eq!(stems.len(), 6, "{stems:?}");
    let o = w.ee(&["ls"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = w.ee(&["decrypt", "bin"]).output().unwrap();
    assert_eq!(o.stdout, bin);

    // Every file opens through `ee <name>` in a real shell.
    let var = |s: &str| match s {
        "a" => "V_a",
        "b.env" => "V_b",
        "ls" => "V_ls",
        "x" => "V_x",
        "bin" => "V_bin",
        _ => "V_xp",
    };
    let items: Vec<(String, String)> = stems
        .iter()
        .map(|s| (s.clone(), var(s).to_string()))
        .collect();
    let o = session(&w, sh, &open_script(sh, &items), true);
    for s in &stems {
        let want = match s.as_str() {
            "x" => "old".to_string(),
            "bin" => String::new(), // not shell text: exit 1, nothing set
            "a" | "b.env" | "ls" => format!("{MARKER}_{}", s.replace(".env", "")),
            _ => format!("{MARKER}_xp"),
        };
        let st = if s == "bin" { "1" } else { "0" };
        assert_eq!(kv(&o, &format!("st_{s}")), st, "{sh} {s}: {}", err(&o));
        assert_eq!(kv(&o, s), want, "{sh} {s}: {}", err(&o));
    }
    assert!(err(&o).contains("not shell text"), "{}", err(&o));
    no_leaks_except(&w, &o, &skip);
}

#[test]
fn e2e_migrate_every_file_bash() {
    migrate_every_file("bash");
}

#[test]
fn e2e_migrate_every_file_zsh() {
    migrate_every_file("zsh");
}

#[test]
fn e2e_migrate_every_file_fish() {
    migrate_every_file("fish");
}

/// A plain file named like a fish quote-escape must not run code under the fish wrapper.
#[test]
fn fish_quoting_blocks_injection() {
    if !have("fish") {
        eprintln!("skip: fish not installed");
        return;
    }
    let w = World::new();
    let name = "a\\'; echo INJECTED #";
    w.plain(name, "export V_inj=fine\n");
    let script = "magic init fish | source\n\
        set N 'a\\\\\\'; echo INJECTED #'\n\
        ee $N\n\
        echo \"@v=$V_inj\"\n";
    let o = session(&w, "fish", script, true);
    assert!(!out(&o).contains("INJECTED"), "{}\n{}", out(&o), err(&o));
    assert_eq!(kv(&o, "v"), "fine", "{}", err(&o));
}

/// Runs `ee <args>` on a pty (util-linux `script`), sending `keys` each time `wait_for` appears.
/// Returns (pty output, exit status). `None` when `script` is missing.
fn on_pty(w: &World, args: &[&str], wait_for: &str, keys: &str) -> Option<(String, i32)> {
    use std::io::{Read, Write};
    if !Command::new("script")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        assert!(
            std::env::var("MAGIC_REQUIRE_SHELLS").as_deref() != Ok("1"),
            "script(1) is required (MAGIC_REQUIRE_SHELLS=1) but missing"
        );
        return None;
    }
    let mut ee = w.ee(args);
    ee.env_remove("MAGIC_EE_NO_TTY");
    let mut cmd = format!("'{}'", ee.get_program().to_string_lossy());
    for a in ee.get_args() {
        cmd.push_str(&format!(" '{}'", a.to_string_lossy()));
    }
    let mut c = Command::new("script");
    c.args(["-qec", &cmd, "/dev/null"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in ee.get_envs() {
        if let Some(v) = v {
            c.env(k, v);
        }
    }
    let mut child = c.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut seen = Vec::new();
    let mut sent = false;
    let mut from = 0;
    let t = Instant::now();
    let mut buf = [0u8; 4096];
    loop {
        let n = stdout.read(&mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        seen.extend_from_slice(&buf[..n]);
        if String::from_utf8_lossy(&seen[from..]).contains(wait_for) {
            from = seen.len();
            std::thread::sleep(Duration::from_millis(300));
            let _ = stdin.write_all(keys.as_bytes());
            let _ = stdin.flush();
            sent = true;
        }
        assert!(t.elapsed() < Duration::from_secs(30), "pty run hangs");
    }
    let st = child.wait().unwrap();
    assert!(
        sent,
        "never saw {wait_for:?}: {}",
        String::from_utf8_lossy(&seen)
    );
    Some((
        String::from_utf8_lossy(&seen).into_owned(),
        st.code().unwrap_or(-1),
    ))
}

/// Interactive `ee <plain>`: `1` (yes) encrypts it, `2` (no) leaves it plain with a warning.
#[test]
fn plain_prompt_on_pty() {
    for (key, encrypted) in [("1", true), ("2", false)] {
        let w = World::new();
        w.plain("a", &format!("export V_a={MARKER}_a\n"));
        let Some((o, st)) = on_pty(&w, &["a"], "encrypt", key) else {
            eprintln!("skip: no script(1)");
            return;
        };
        // With a tty on stdout there is no wrapper: sourcing ends with a hint (exit 2).
        assert!(st == 0 || st == 2, "key {key}: {st} {o}");
        assert_eq!(
            w.store().join("a.age").exists(),
            encrypted,
            "key {key}: {o}"
        );
        assert_eq!(w.store().join("a").exists(), !encrypted, "key {key}: {o}");
        if encrypted {
            w.assert_no_marker();
        } else {
            assert!(o.contains("not encrypted"), "key {key}: {o}");
        }
    }
}
