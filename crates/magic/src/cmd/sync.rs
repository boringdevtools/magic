//! `magic sync` (`sy`): one-way continuous sync SOURCE -> DEST via rclone or rsync.
//!
//! Jobs live in `$XDG_CONFIG_HOME/magic/sync.toml`. `run` syncs once, then waits
//! for changes with `inotifywait` (interval-only without it), debounces and syncs
//! again. `install` registers a systemd user unit `magic-sync@<job>`.

mod config;
mod plan;

use anyhow::{Context, Result, bail};
use config::Job;
use plan::Step;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const USAGE: &str = "usage: magic sync <command>   (alias: sy)

  run [JOB...]        watch and sync continuously (default: all jobs)
  once [JOB...]       sync once and exit
  list                list configured jobs
  config [--init]     show the effective config; --init writes a commented example
  install [JOB...]    systemd user unit magic-sync@<job> (--force overwrites the template)
  uninstall [JOB...]  stop and disable the unit
  status              show job and unit state

Config: $XDG_CONFIG_HOME/magic/sync.toml (default ~/.config/magic/sync.toml).
WARNING: a sync deletes files at the destination that are not in the source.
Needs rclone or rsync; inotifywait (watching) and notify-send are optional.";

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

fn cfg_path() -> PathBuf {
    config::config_path(std::env::var("XDG_CONFIG_HOME").ok().as_deref(), &home())
}

fn load() -> Result<Vec<Job>> {
    let p = cfg_path();
    let text = std::fs::read_to_string(&p).with_context(|| {
        format!(
            "no config at {} (create one: magic sync config --init)",
            p.display()
        )
    })?;
    config::parse(&text, &home())
}

fn select(all: Vec<Job>, names: &[String]) -> Result<Vec<Job>> {
    if all.is_empty() {
        bail!("no jobs in {}", cfg_path().display());
    }
    if names.is_empty() {
        return Ok(all);
    }
    names
        .iter()
        .map(|n| {
            all.iter()
                .find(|j| &j.name == n)
                .cloned()
                .with_context(|| format!("no job named {n:?} (see `magic sync list`)"))
        })
        .collect()
}

fn have(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

fn notify(j: &Job, msg: &str) {
    if j.notify && have("notify-send") {
        let _ = Command::new("notify-send")
            .args(["magic sync", &format!("{}: {msg}", j.name)])
            .status();
    }
}

/// Safety checks before any sync of `j`.
fn check_ready(j: &Job) -> Result<()> {
    if j.dest.trim().is_empty() {
        bail!("job {}: dest is empty", j.name);
    }
    if !Path::new(&j.source).is_dir() {
        bail!("job {}: source {} is not a directory", j.name, j.source);
    }
    let (prog, _) = plan::sync_command(j);
    if !have(&prog) {
        bail!("job {}: `{prog}` not found in PATH", j.name);
    }
    Ok(())
}

fn sync_once(j: &Job) -> Result<()> {
    let (prog, args) = plan::sync_command(j);
    eprintln!("[{}] {prog} {}", j.name, args.join(" "));
    let st = Command::new(&prog)
        .args(&args)
        .status()
        .with_context(|| format!("running {prog}"))?;
    if !st.success() {
        bail!("job {}: {prog} failed ({st})", j.name);
    }
    Ok(())
}

fn watch(j: &Job, watcher: bool) {
    notify(j, "started");
    let mut first = true;
    loop {
        if first || !watcher {
            // Initial sync, or interval-only mode.
            if !first {
                std::thread::sleep(j.interval);
            }
            first = false;
            report(j, sync_once(j), false);
            if !watcher {
                continue;
            }
        }
        let code = Command::new("inotifywait")
            .args(plan::watch_args(j))
            .stdout(Stdio::null())
            .status()
            .ok()
            .and_then(|s| s.code());
        match plan::on_inotify_exit(code) {
            Step::Debounce => {
                // Changes during the delay are picked up by the sync below.
                std::thread::sleep(j.delay);
                report(j, sync_once(j), true);
            }
            Step::SyncNow => report(j, sync_once(j), false),
            Step::Backoff => {
                notify(j, "inotifywait failed");
                std::thread::sleep(plan::BACKOFF);
            }
        }
    }
}

fn report(j: &Job, r: Result<()>, announce: bool) {
    match r {
        Ok(()) if announce => notify(j, "Synchronized new file changes"),
        Ok(()) => {}
        Err(e) => {
            eprintln!("magic sync: {e:#}");
            notify(j, &format!("error: {e}"));
            std::thread::sleep(plan::BACKOFF);
        }
    }
}

fn cmd_run(names: &[String]) -> Result<()> {
    let jobs = select(load()?, names)?;
    for j in &jobs {
        check_ready(j)?;
    }
    let watcher = have("inotifywait");
    if !watcher {
        eprintln!(
            "magic sync: inotifywait not found; syncing every interval only (install inotify-tools)"
        );
    }
    let handles: Vec<_> = jobs
        .into_iter()
        .map(|j| std::thread::spawn(move || watch(&j, watcher)))
        .collect();
    for h in handles {
        let _ = h.join();
    }
    Ok(())
}

fn cmd_once(names: &[String]) -> Result<()> {
    let jobs = select(load()?, names)?;
    let mut failed = 0;
    for j in &jobs {
        if let Err(e) = check_ready(j).and_then(|()| sync_once(j)) {
            eprintln!("magic sync: {e:#}");
            failed += 1;
        }
    }
    if failed > 0 {
        bail!("{failed} job(s) failed");
    }
    Ok(())
}

fn secs(d: Duration) -> String {
    format!("{}s", d.as_secs())
}

fn describe(j: &Job, full: bool) -> String {
    let (prog, args) = plan::sync_command(j);
    let mut s = format!(
        "{}: {} -> {} ({:?}, {:?})",
        j.name, j.source, j.dest, j.backend, j.mode
    );
    if full {
        s += &format!(
            "\n  events={} delay={} interval={} notify={} dry_run={}\n  command: {prog} {}",
            j.events.join(","),
            secs(j.delay),
            secs(j.interval),
            j.notify,
            j.dry_run,
            args.join(" ")
        );
    }
    s
}

fn cmd_config(args: &[String]) -> Result<()> {
    let p = cfg_path();
    if args.iter().any(|a| a == "--init") {
        if p.exists() {
            bail!("{} exists; not overwriting", p.display());
        }
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, config::EXAMPLE)?;
        eprintln!(
            "wrote {}: edit it, then `magic sync once <job>`",
            p.display()
        );
        return Ok(());
    }
    println!("# {}", p.display());
    for j in load()? {
        println!("{}", describe(&j, true));
    }
    Ok(())
}

fn systemctl(args: &[&str]) -> Result<bool> {
    Ok(Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()?
        .success())
}

fn unit_dir() -> PathBuf {
    let base = match std::env::var("XDG_CONFIG_HOME") {
        Ok(x) if !x.is_empty() => PathBuf::from(x),
        _ => PathBuf::from(home()).join(".config"),
    };
    base.join("systemd/user")
}

fn cmd_install(args: &[String]) -> Result<()> {
    let force = args.iter().any(|a| a == "--force");
    let names: Vec<String> = args.iter().filter(|a| *a != "--force").cloned().collect();
    let jobs = select(load()?, &names)?;
    if !have("systemctl") {
        bail!("systemctl not found: systemd user units are unavailable here");
    }
    let user = std::env::var("USER").unwrap_or_default();
    let linger = Command::new("loginctl")
        .args(["show-user", &user, "-p", "Linger"])
        .output()
        .map(|o| plan::linger_enabled(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or(false);
    if !linger {
        eprintln!(
            "warning: lingering is off, so jobs stop when you log out. Enable: sudo loginctl enable-linger {user}"
        );
    }
    let exe = std::env::current_exe()?;
    let text = plan::unit_text(&exe.to_string_lossy());
    let path = unit_dir().join("magic-sync@.service");
    match std::fs::read_to_string(&path) {
        Ok(old) if old == text => {}
        Ok(_) if !force => bail!(
            "{} exists and differs; use --force to overwrite",
            path.display()
        ),
        _ => {
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(&path, &text)?;
            eprintln!("wrote {}", path.display());
        }
    }
    systemctl(&["daemon-reload"])?;
    for j in &jobs {
        check_ready(j)?;
        let u = plan::unit_name(&j.name);
        if !systemctl(&["enable", "--now", &u])? {
            bail!("systemctl enable --now {u} failed");
        }
        eprintln!("enabled {u}; logs: journalctl --user -u {u} -f");
    }
    Ok(())
}

fn cmd_uninstall(names: &[String]) -> Result<()> {
    let jobs = select(load()?, names)?;
    for j in &jobs {
        let u = plan::unit_name(&j.name);
        if systemctl(&["disable", "--now", &u])? {
            eprintln!("disabled {u}");
        }
    }
    Ok(())
}

fn cmd_status() -> Result<()> {
    for j in load()? {
        let u = plan::unit_name(&j.name);
        let state = Command::new("systemctl")
            .args(["--user", "is-active", &u])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_else(|_| "unknown".into());
        println!("{}  [{u}: {state}]", describe(&j, false));
    }
    Ok(())
}

pub fn run(args: Vec<String>) -> Result<()> {
    let rest = args.get(1..).unwrap_or(&[]);
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("run") => cmd_run(rest),
        Some("once") => cmd_once(rest),
        Some("list") => {
            for j in load()? {
                println!("{}", describe(&j, false));
            }
            Ok(())
        }
        Some("config") => cmd_config(rest),
        Some("install") => cmd_install(rest),
        Some("uninstall") => cmd_uninstall(rest),
        Some("status") => cmd_status(),
        Some(other) => bail!("unknown command {other:?}\n{USAGE}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn once_rsync_between_temp_dirs() {
        if !have("rsync") {
            eprintln!("skipping: rsync not installed");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let (s, t) = (d.path().join("src"), d.path().join("dst"));
        std::fs::create_dir_all(s.join("sub")).unwrap();
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(s.join("sub/a.txt"), "hi").unwrap();
        std::fs::write(t.join("extra.txt"), "gone").unwrap();
        let text = format!(
            "[[job]]\nname=\"t\"\nsource=\"{}\"\ndest=\"{}\"\nbackend=\"rsync\"\nnotify=false\n",
            s.display(),
            t.display()
        );
        let j = config::parse(&text, "/h").unwrap().remove(0);
        check_ready(&j).unwrap();
        sync_once(&j).unwrap();
        assert_eq!(std::fs::read_to_string(t.join("sub/a.txt")).unwrap(), "hi");
        assert!(!t.join("extra.txt").exists());
    }

    #[test]
    fn refuses_missing_source() {
        let text =
            "[[job]]\nname=\"t\"\nsource=\"/nonexistent-zz\"\ndest=\"/tmp/x\"\nbackend=\"rsync\"\n";
        let j = config::parse(text, "/h").unwrap().remove(0);
        assert!(check_ready(&j).is_err());
    }

    #[test]
    fn select_names() {
        let t = "[[job]]\nname=\"a\"\nsource=\"s\"\ndest=\"d\"\n[[job]]\nname=\"b\"\nsource=\"s\"\ndest=\"d\"\n";
        let all = config::parse(t, "/h").unwrap();
        assert_eq!(select(all.clone(), &[]).unwrap().len(), 2);
        assert_eq!(select(all.clone(), &["b".into()]).unwrap()[0].name, "b");
        assert!(select(all, &["z".into()]).is_err());
    }
}
