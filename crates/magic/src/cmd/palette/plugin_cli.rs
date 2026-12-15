//! `magic palette plugin enable|disable|remove|list|lint|run` (T3.2). `run` is the CLI side only:
//! it spawns the plugin child directly (no daemon), speaks protocol v1 and relays `cli_out`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::Result;
use palette_core::host::hash::dir_sha256;
use palette_core::host::registry::{self, Installed, StartError, lock_key};
use palette_core::manage;
use palette_core::manifest::{self, Runtime};
use palette_core::paths::Paths;
use palette_core::proto::{
    self, DecodeError, Dirs, HostMsg, PluginMsg, PromptStep, StepKind, Stream,
};

use super::market::{
    INDEX_FILE, coded, enabled_list, entry_matches, entry_mismatch, lint_text, load_settings,
    lock_read, lock_write, parse_index, plugin_dir_in, resolve_installed, save_settings,
    set_enabled,
};
use crate::cmd::teach::store::escape_controls;

fn changed(e: &StartError) -> anyhow::Error {
    match e {
        StartError::Changed { .. } => coded(4, e.message()),
        StartError::Broken { .. } => coded(1, escape_controls(&e.message())),
    }
}

fn manifest_of(inst: &Installed) -> Result<manifest::Manifest> {
    registry::load_manifest(&inst.dir)
        .map_err(|e| coded(1, format!("{}: {}", inst.name, escape_controls(&e))))
}

/// Map a core toggle failure to the CLI's coded error; detail lines go to stderr first.
fn fail(f: manage::Fail) -> anyhow::Error {
    let (last, details) = f
        .lines
        .split_last()
        .map_or(("", &[][..]), |(l, d)| (l.as_str(), d));
    for d in details {
        eprintln!("{}", escape_controls(d));
    }
    coded(f.code, escape_controls(last))
}

pub fn enable(spec: &str, paths: &Paths) -> Result<()> {
    enable_with(spec, paths, false)
}

/// The installed plugin an `enabled` entry names (plain name = first in lock order).
fn resolve_entry<'a>(entry: &str, all: &'a [Installed]) -> Option<&'a Installed> {
    let (n, m) = match entry.split_once('@') {
        Some((n, m)) => (n, Some(m)),
        None => (entry, None),
    };
    all.iter()
        .find(|i| i.name == n && m.is_none_or(|m| m == i.market))
}

/// Enable `spec`. With `swap` (plugin add): an enabled twin (same name, other marketplace, e.g.
/// the bundled `kaihuman@default`) or an enabled bundled plugin with the same mode prefixes is
/// disabled first, with a note, instead of failing on the clash.
pub fn enable_with(spec: &str, paths: &Paths, swap: bool) -> Result<()> {
    let inst = resolve_installed(paths, spec)?;
    if !swap {
        // plain enable: the shared code the palette's plugin manager uses
        let key = lock_key(&inst.name, &inst.market);
        match manage::enable(paths, &inst).map_err(fail)? {
            manage::Done::Changed => eprintln!("enabled {key}"),
            manage::Done::Unchanged => eprintln!("{} is already enabled", inst.name),
        }
        return Ok(());
    }
    registry::verify(&inst).map_err(|e| changed(&e))?;
    let man = manifest_of(&inst)?;
    let mut settings = load_settings(paths)?;
    let mut list = enabled_list(&settings);
    let mut dropped = false;
    if swap {
        // A plain name in the list meant the plugin installed before this one: resolve it
        // without `inst` (which `plugin add` has just put into the lock).
        let all: Vec<Installed> = registry::installed(paths)
            .unwrap_or_default()
            .into_iter()
            .filter(|i| !(i.name == inst.name && i.market == inst.market))
            .collect();
        let mut kept = Vec::new();
        for e in list {
            let other = resolve_entry(&e, &all);
            let why = other.and_then(|i| {
                if i.name == inst.name {
                    return Some("same plugin from another marketplace");
                }
                let om = registry::load_manifest(&i.dir).ok()?;
                let shares = om
                    .modes
                    .iter()
                    .any(|a| man.modes.iter().any(|b| a.prefix == b.prefix));
                (om.runtime == Runtime::Bundled && shares)
                    .then_some("bundled plugin with the same mode prefixes")
            });
            match (other, why) {
                (Some(i), Some(why)) => {
                    eprintln!(
                        "note: disabled {} ({why}); `magic palette plugin enable {}` switches back",
                        lock_key(&i.name, &i.market),
                        lock_key(&i.name, &i.market)
                    );
                    dropped = true;
                }
                _ => kept.push(e),
            }
        }
        list = kept;
    }
    // prefixes taken by built-ins and by the other enabled plugins
    let mut taken: Vec<(String, String)> = palette_core::modes::RESERVED_PREFIXES
        .iter()
        .map(|p| (p.to_string(), "built-in".to_string()))
        .collect();
    let others: Vec<String> = list
        .iter()
        .filter(|e| !entry_matches(e, &inst))
        .cloned()
        .collect();
    let (ok, _) = registry::enabled(paths, &others);
    for o in &ok {
        for md in &o.manifest.modes {
            taken.push((md.prefix.clone(), o.manifest.name.clone()));
        }
    }
    let clashes = manifest::prefix_clashes(&man, &taken);
    if !clashes.is_empty() {
        for c in &clashes {
            eprintln!("{}: {}", inst.name, escape_controls(&c.to_string()));
        }
        return Err(coded(1, format!("{} not enabled: prefix clash", inst.name)));
    }
    if list.iter().any(|e| entry_matches(e, &inst)) {
        if dropped {
            set_enabled(&mut settings, &list);
            save_settings(paths, &settings)?;
        }
        eprintln!("{} is already enabled", inst.name);
        return Ok(());
    }
    let several = registry::installed(paths)
        .map(|v| v.iter().filter(|i| i.name == inst.name).count() > 1)
        .unwrap_or(false);
    list.push(if several {
        lock_key(&inst.name, &inst.market)
    } else {
        inst.name.clone()
    });
    set_enabled(&mut settings, &list);
    save_settings(paths, &settings)?;
    eprintln!("enabled {}", lock_key(&inst.name, &inst.market));
    Ok(())
}

pub fn disable(spec: &str, paths: &Paths) -> Result<()> {
    let inst = resolve_installed(paths, spec)?;
    manage::disable(paths, &inst).map_err(fail)?;
    eprintln!("disabled {}", lock_key(&inst.name, &inst.market));
    Ok(())
}

pub fn remove(spec: &str, paths: &Paths) -> Result<()> {
    let inst = resolve_installed(paths, spec)?;
    let mut settings = load_settings(paths)?;
    let list = enabled_list(&settings);
    let kept: Vec<String> = list
        .iter()
        .filter(|e| !entry_matches(e, &inst))
        .cloned()
        .collect();
    if kept.len() != list.len() {
        set_enabled(&mut settings, &kept);
        save_settings(paths, &settings)?;
    }
    let mut lock = lock_read(paths)?;
    lock.plugin.remove(&lock_key(&inst.name, &inst.market));
    lock_write(paths, &lock)?;
    let _ = fs::remove_dir_all(&inst.dir);
    eprintln!("removed {}", lock_key(&inst.name, &inst.market));
    Ok(())
}

pub fn list(paths: &Paths) -> Result<()> {
    let all = registry::installed(paths).map_err(|e| coded(1, escape_controls(&e)))?;
    let on = enabled_list(&load_settings(paths)?);
    for inst in all {
        let version = registry::load_manifest(&inst.dir)
            .map(|m| m.version)
            .unwrap_or_else(|_| "?".into());
        let state = if on.iter().any(|e| entry_matches(e, &inst)) {
            "enabled"
        } else {
            "disabled"
        };
        let integrity = match registry::verify(&inst) {
            Ok(()) => "ok",
            Err(StartError::Changed { .. }) => "changed",
            Err(StartError::Broken { .. }) => "broken",
        };
        println!(
            "{}\t{}\t{}\t{state}\t{integrity}",
            inst.name,
            inst.market,
            escape_controls(&version)
        );
    }
    Ok(())
}

/// `plugin lint [dir]`: `<dir>/plugin.toml` and/or every plugin of `<dir>/palette-index.toml`.
pub fn lint(dir: Option<&str>) -> Result<()> {
    let dir = Path::new(dir.unwrap_or("."));
    let (mut bad, mut mismatch, mut found) = (false, false, false);
    let pt = dir.join("plugin.toml");
    if pt.exists() {
        found = true;
        match fs::read_to_string(&pt) {
            Ok(t) => bad |= lint_text(&pt.display().to_string(), &t).1,
            Err(e) => {
                eprintln!("{}: error: {e}", pt.display());
                bad = true;
            }
        }
    }
    let it = dir.join(INDEX_FILE);
    if it.exists() {
        found = true;
        let shown = it.display().to_string();
        let idx = fs::read_to_string(&it)
            .map_err(|e| e.to_string())
            .and_then(|t| parse_index(&t));
        match idx {
            Err(e) => {
                eprintln!("{shown}: error: {}", escape_controls(&e));
                bad = true;
            }
            Ok(idx) => {
                for e in &idx.plugins {
                    let pdir = match plugin_dir_in(dir, &e.path) {
                        Ok(p) => p,
                        Err(err) => {
                            eprintln!("{shown}: error: {err}");
                            bad = true;
                            continue;
                        }
                    };
                    match dir_sha256(&pdir) {
                        Ok(h) if h == e.sha256 => {}
                        Ok(h) => {
                            eprintln!(
                                "{shown}: {}: sha256 is {h}, the index says {}",
                                escape_controls(&e.name),
                                e.sha256
                            );
                            mismatch = true;
                        }
                        Err(m) => {
                            eprintln!("{shown}: error: {}: {}", e.path, escape_controls(&m));
                            bad = true;
                        }
                    }
                    let file = pdir.join("plugin.toml");
                    match fs::read_to_string(&file) {
                        Ok(t) => {
                            let (m, b) = lint_text(&file.display().to_string(), &t);
                            bad |= b;
                            if let Some(why) = m.and_then(|m| entry_mismatch(e, &m)) {
                                eprintln!("{}: error: {}", file.display(), escape_controls(&why));
                                bad = true;
                            }
                        }
                        Err(err) => {
                            eprintln!("{}: error: {err}", file.display());
                            bad = true;
                        }
                    }
                }
            }
        }
    }
    if !found {
        return Err(coded(
            1,
            format!("no plugin.toml or {INDEX_FILE} in {}", dir.display()),
        ));
    }
    if mismatch {
        return Err(coded(4, "sha256 differs from the index"));
    }
    if bad {
        return Err(coded(1, ""));
    }
    eprintln!("ok");
    Ok(())
}

// ---- plugin run ----

/// Where prompt steps are asked.
pub trait PromptIo {
    fn say(&mut self, s: &str);
    fn line(&mut self, masked: bool) -> std::result::Result<String, String>;
}

/// Collect the answers of `steps`; `Err` = cancelled or invalid.
pub fn collect(
    steps: &[PromptStep],
    io: &mut dyn PromptIo,
) -> std::result::Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for s in steps {
        let label = escape_controls(&s.label);
        let val = match s.kind {
            StepKind::Text => {
                let def = s.value.clone().unwrap_or_default();
                let hint = s.placeholder.as_deref().unwrap_or("");
                if def.is_empty() {
                    io.say(&format!("{label} {}: ", escape_controls(hint)));
                } else {
                    io.say(&format!("{label} [{}]: ", escape_controls(&def)));
                }
                let l = io.line(false)?;
                if l.is_empty() { def } else { l }
            }
            StepKind::Masked => {
                io.say(&format!("{label}: "));
                io.line(true)?
            }
            StepKind::Choice => {
                for (i, c) in s.choices.iter().enumerate() {
                    io.say(&format!("  {}) {}\n", i + 1, escape_controls(&c.title)));
                }
                io.say(&format!("{label} [1-{}]: ", s.choices.len()));
                let l = io.line(false)?;
                let pick = l
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .and_then(|n| s.choices.get(n))
                    .or_else(|| s.choices.iter().find(|c| c.id == l.trim()));
                match pick {
                    Some(c) => c.id.clone(),
                    None => return Err("invalid choice".into()),
                }
            }
            StepKind::Confirm => {
                let word = s.word.clone().unwrap_or_else(|| "yes".into());
                io.say(&format!("{label} (type {}): ", escape_controls(&word)));
                if io.line(false)?.trim() != word {
                    return Err("not confirmed".into());
                }
                word
            }
        };
        out.insert(s.name.clone(), val);
    }
    Ok(out)
}

struct Tty {
    r: BufReader<fs::File>,
    w: fs::File,
}

impl Tty {
    fn open() -> Option<Tty> {
        let f = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .ok()?;
        Some(Tty {
            w: f.try_clone().ok()?,
            r: BufReader::new(f),
        })
    }

    fn echo(&self, on: bool) {
        if let Ok(stdin) = self.w.try_clone() {
            let _ = Command::new("stty")
                .arg(if on { "echo" } else { "-echo" })
                .stdin(stdin)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl PromptIo for Tty {
    fn say(&mut self, s: &str) {
        let _ = self.w.write_all(s.as_bytes());
        let _ = self.w.flush();
    }

    fn line(&mut self, masked: bool) -> std::result::Result<String, String> {
        if masked {
            self.echo(false);
        }
        let mut l = String::new();
        let res = self.r.read_line(&mut l);
        if masked {
            self.echo(true);
            self.say("\n");
        }
        res.map_err(|e| e.to_string())?;
        Ok(l.trim_end_matches(['\n', '\r']).to_string())
    }
}

enum Ev {
    Msg(PluginMsg),
    Bad(String),
    Eof,
}

fn reader(out: impl Read + Send + 'static, tx: mpsc::Sender<Ev>) {
    std::thread::spawn(move || {
        let mut r = BufReader::new(out);
        loop {
            let mut buf = String::new();
            let n = (&mut r)
                .take(proto::MAX_LINE as u64 + 2)
                .read_line(&mut buf);
            let ev = match n {
                Ok(0) => Ev::Eof,
                Ok(_) if !buf.ends_with('\n') && buf.len() > proto::MAX_LINE => {
                    let _ = tx.send(Ev::Bad(DecodeError::Oversize(buf.len()).to_string()));
                    Ev::Eof
                }
                Ok(_) if buf.trim().is_empty() => continue,
                Ok(_) => match proto::decode_plugin(&buf) {
                    Ok(m) => Ev::Msg(m),
                    Err(e) => Ev::Bad(e.to_string()),
                },
                Err(e) => {
                    let _ = tx.send(Ev::Bad(e.to_string()));
                    Ev::Eof
                }
            };
            let end = matches!(ev, Ev::Eof);
            if tx.send(ev).is_err() || end {
                return;
            }
        }
    });
}

fn send(stdin: &mut ChildStdin, m: &HostMsg) -> bool {
    let mut line = proto::encode(m);
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .and_then(|()| stdin.flush())
        .is_ok()
}

fn wait_for(child: &mut Child, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// `shutdown`, then SIGTERM after 2 s, SIGKILL after 4 s.
fn stop(mut child: Child, mut stdin: ChildStdin) {
    send(&mut stdin, &HostMsg::Shutdown);
    drop(stdin);
    if wait_for(&mut child, Duration::from_secs(2)) {
        return;
    }
    #[cfg(unix)]
    {
        use nix::sys::signal::{Signal, kill};
        use nix::unistd::Pid;
        if let Ok(pid) = i32::try_from(child.id()) {
            let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);
        }
    }
    if !wait_for(&mut child, Duration::from_secs(2)) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn command_for(man: &manifest::Manifest, dir: &Path) -> Result<Command> {
    match man.runtime {
        Runtime::Declarative => Err(coded(1, "a declarative plugin has no CLI")),
        Runtime::Exec => {
            let a0 = man.exec.first().map_or("", String::as_str);
            let prog = if a0.contains('/') {
                dir.join(a0.strip_prefix("./").unwrap_or(a0))
                    .to_string_lossy()
                    .into_owned()
            } else {
                a0.to_string()
            };
            let mut c = Command::new(prog);
            c.args(&man.exec[1..]);
            Ok(c)
        }
        Runtime::Bundled => {
            let next_to = std::env::current_exe()
                .ok()
                .and_then(|e| e.parent().map(|p| p.join("magic-palette")))
                .filter(|p| p.exists());
            let mut c = Command::new(next_to.unwrap_or_else(|| "magic-palette".into()));
            c.args(["--plugin", &man.name]);
            Ok(c)
        }
    }
}

pub fn run(spec: &str, argv: &[String], paths: &Paths) -> Result<()> {
    let inst = resolve_installed(paths, spec)?;
    let settings = load_settings(paths)?;
    if !enabled_list(&settings)
        .iter()
        .any(|e| entry_matches(e, &inst))
    {
        return Err(coded(
            1,
            format!(
                "{} is not enabled: magic palette plugin enable {}",
                inst.name, inst.name
            ),
        ));
    }
    registry::verify(&inst).map_err(|e| changed(&e))?;
    let man = manifest_of(&inst)?;
    let cmds: Vec<String> = man
        .cli
        .as_ref()
        .map(|c| c.commands.clone())
        .unwrap_or_default();
    let Some(first) = argv.first().filter(|a| cmds.contains(a)) else {
        return Err(coded(
            2,
            format!(
                "{}: commands: {}",
                inst.name,
                if cmds.is_empty() {
                    "none".into()
                } else {
                    cmds.join(", ")
                }
            ),
        ));
    };
    let _ = first;
    let mut cmd = command_for(&man, &inst.dir)?;
    cmd.current_dir(&inst.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut child = cmd.spawn().map_err(|e| {
        coded(
            1,
            format!(
                "cannot start {}: {}",
                inst.name,
                escape_controls(&e.to_string())
            ),
        )
    })?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Err(coded(1, "no pipes to the plugin"));
    };
    let (tx, rx) = mpsc::channel();
    reader(stdout, tx);
    let res = drive(&inst, argv, &mut stdin, &rx);
    stop(child, stdin);
    let code = res.map_err(|m| coded(1, m))?;
    // process::exit keeps the low 8 bits: 256 would read as success.
    match code {
        0 => Ok(()),
        1..=255 => Err(coded(code, "")),
        _ => Err(coded(1, "")),
    }
}

fn locale() -> String {
    std::env::var("LANG")
        .ok()
        .and_then(|l| l.split(['.', '@']).next().map(String::from))
        .filter(|l| !l.is_empty() && l != "C" && l != "POSIX")
        .unwrap_or_else(|| "en".into())
}

fn drive(
    inst: &Installed,
    argv: &[String],
    stdin: &mut ChildStdin,
    rx: &mpsc::Receiver<Ev>,
) -> std::result::Result<i32, String> {
    let tty = std::io::stdin().is_terminal();
    let d: Dirs = Paths::from_env().plugin_dirs(&inst.name);
    let hello = HostMsg::Hello {
        v: proto::VERSION,
        host: format!("magic/{}", env!("CARGO_PKG_VERSION")),
        locale: locale(),
        dirs: d,
        caps: if tty {
            vec![proto::CAP_TTY.into()]
        } else {
            vec![]
        },
    };
    if !send(stdin, &hello) {
        return Err("the plugin closed its input".into());
    }
    let ready_by = Instant::now() + Duration::from_millis(proto::READY_TIMEOUT_MS);
    loop {
        let left = ready_by.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(Ev::Msg(PluginMsg::Ready { v, .. })) if v == proto::VERSION => break,
            Ok(Ev::Msg(PluginMsg::Ready { v, .. })) => {
                return Err(format!("plugin speaks protocol {v}, want 1"));
            }
            Ok(Ev::Msg(PluginMsg::Error { message, .. })) => {
                return Err(escape_controls(&message));
            }
            Ok(Ev::Msg(_)) => {}
            Ok(Ev::Bad(e)) => eprintln!("palette: plugin {}: {}", inst.name, escape_controls(&e)),
            Ok(Ev::Eof) | Err(RecvTimeoutError::Disconnected) => {
                return Err("the plugin exited before `ready`".into());
            }
            Err(RecvTimeoutError::Timeout) => return Err("no `ready` within 3 s".into()),
        }
    }
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut id = 1u64;
    send(
        stdin,
        &HostMsg::Cli {
            id,
            argv: argv.to_vec(),
            tty,
            cwd,
        },
    );
    loop {
        match rx.recv() {
            Ok(Ev::Msg(m)) => match m {
                PluginMsg::CliOut { stream, text, .. } => match stream {
                    Stream::Out => {
                        let mut o = std::io::stdout().lock();
                        let _ = o.write_all(text.as_bytes());
                        let _ = o.flush();
                    }
                    Stream::Err => {
                        let mut o = std::io::stderr().lock();
                        let _ = o.write_all(text.as_bytes());
                        let _ = o.flush();
                    }
                },
                PluginMsg::Done { code, toast, .. } => {
                    if let Some(t) = toast {
                        eprintln!("{}", escape_controls(&t));
                    }
                    return Ok(code.unwrap_or(0));
                }
                PluginMsg::Error { message, .. } => {
                    eprintln!(
                        "palette: plugin {}: {}",
                        inst.name,
                        escape_controls(&message)
                    );
                    return Ok(1);
                }
                PluginMsg::Prompt {
                    title,
                    action,
                    item,
                    steps,
                    ..
                } => {
                    let Some(mut t) = Tty::open() else {
                        return Err("the plugin asks for input but there is no terminal".into());
                    };
                    t.say(&format!("{}\n", escape_controls(&title)));
                    let inputs = collect(&steps, &mut t)?;
                    id += 1;
                    send(
                        stdin,
                        &HostMsg::Action {
                            id,
                            action,
                            item,
                            inputs,
                        },
                    );
                }
                PluginMsg::Detail { title, text, .. } => {
                    println!("{}\n{}", escape_controls(&title), escape_controls(&text));
                    return Ok(0);
                }
                PluginMsg::Effect { rid: Some(rid), .. } => {
                    send(
                        stdin,
                        &HostMsg::EffectResult {
                            rid,
                            ok: false,
                            value: None,
                            error: Some("not supported in plugin run".into()),
                        },
                    );
                }
                _ => {}
            },
            Ok(Ev::Bad(e)) => eprintln!("palette: plugin {}: {}", inst.name, escape_controls(&e)),
            Ok(Ev::Eof) | Err(_) => return Err("the plugin exited without `done`".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::proto::Choice;

    struct Fake {
        answers: Vec<&'static str>,
        said: String,
        masked_seen: Vec<bool>,
    }

    impl PromptIo for Fake {
        fn say(&mut self, s: &str) {
            self.said.push_str(s);
        }
        fn line(&mut self, masked: bool) -> std::result::Result<String, String> {
            self.masked_seen.push(masked);
            Ok(self.answers.remove(0).to_string())
        }
    }

    fn step(name: &str, kind: StepKind) -> PromptStep {
        PromptStep {
            name: name.into(),
            label: name.into(),
            kind,
            placeholder: None,
            value: None,
            choices: vec![],
            word: None,
        }
    }

    #[test]
    fn prompt_steps() {
        let mut t = step("t", StepKind::Text);
        t.value = Some("dflt".into());
        let mut c = step("c", StepKind::Choice);
        c.choices = vec![
            Choice {
                id: "a".into(),
                title: "A".into(),
            },
            Choice {
                id: "b".into(),
                title: "B".into(),
            },
        ];
        let mut w = step("w", StepKind::Confirm);
        w.word = Some("DELETE".into());
        let steps = vec![t, step("m", StepKind::Masked), c, w];
        let mut io = Fake {
            answers: vec!["", "s3cret", "2", "DELETE"],
            said: String::new(),
            masked_seen: vec![],
        };
        let got = collect(&steps, &mut io).unwrap();
        assert_eq!(got["t"], "dflt");
        assert_eq!(got["m"], "s3cret");
        assert_eq!(got["c"], "b");
        assert_eq!(got["w"], "DELETE");
        assert_eq!(io.masked_seen, vec![false, true, false, false]);
        assert!(!io.said.contains("s3cret"));
        let mut io = Fake {
            answers: vec!["nope"],
            said: String::new(),
            masked_seen: vec![],
        };
        assert!(collect(&steps[3..], &mut io).is_err());
        let mut io = Fake {
            answers: vec!["9"],
            said: String::new(),
            masked_seen: vec![],
        };
        assert!(collect(&steps[2..3], &mut io).is_err());
    }
}
