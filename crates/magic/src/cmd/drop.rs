//! `magic drop`: receive files from an iPhone (iOS Shortcut) over HTTPS.
//! Design and decisions (D1..): `docs/plans/drop-plan.md`.
#![allow(dead_code)] // removed when the lanes are merged

pub mod config;
pub mod server;
mod setup;
pub mod tls;
mod unit;

use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

use crate::cmd::common;
use config::{Config, Paths};

const USAGE: &str = "usage: magic drop [command]

  run                 receive files (the default)
  setup               create certificate and key, print the iPhone steps
                      [--host NAME|IP]...  more names for the certificate
                      [--force]            new certificate and key
  key                 new key; the old one stops working at once
  install [--force]   systemd user unit magic-drop.service; --force overwrites it
  uninstall           stop, disable and remove the unit
  status              names, port, folder, certificate and unit state
  config              show the effective config

Config: $XDG_CONFIG_HOME/magic/drop.toml (default ~/.config/magic/drop.toml):
dir, port, max_mb, notify.";

const UNIT: &str = "magic-drop.service";

/// Exit code 2.
#[derive(Debug)]
struct Usage(String);

impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Usage {}

fn usage(what: impl std::fmt::Display) -> anyhow::Error {
    Usage(format!("{what}\n{USAGE}")).into()
}

/// Where config and state live.
struct Env {
    home: String,
    config: PathBuf,
    paths: Paths,
}

impl Env {
    fn new() -> Result<Env> {
        let home = std::env::var("HOME").unwrap_or_default();
        if !home.starts_with('/') {
            bail!("HOME is not set to an absolute path");
        }
        // Relative XDG values are ignored (XDG base directory spec).
        let xdg = |var: &str, fallback: &str| {
            std::env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| PathBuf::from(&home).join(fallback))
        };
        Ok(Env {
            config: xdg("XDG_CONFIG_HOME", ".config").join("magic/drop.toml"),
            paths: Paths {
                state: xdg("XDG_STATE_HOME", ".local/state").join("magic/drop"),
            },
            home,
        })
    }

    /// The config; every problem is one stderr line.
    fn config(&self) -> Config {
        let text = match std::fs::read_to_string(&self.config) {
            Ok(text) => text,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("drop.toml: cannot read, using the defaults: {e}");
                }
                String::new()
            }
        };
        let (config, problems) = config::parse(&text);
        for line in problems {
            eprintln!("{line}");
        }
        config
    }

    fn drop_dir(&self, config: &Config) -> PathBuf {
        common::expand_home(&config.dir, &self.home).into()
    }

    /// The certificate names; an error with a hint when `setup` has not run.
    fn set_up(&self) -> Result<Vec<String>> {
        let names = tls::names(&self.paths);
        // `server_config` fails when the private key is missing or not the certificate's.
        let complete = self.paths.auth().is_file()
            && self.paths.ca().is_file()
            && tls::server_config(&self.paths).is_ok();
        match names {
            Ok(names) if complete => Ok(names),
            _ => bail!("not set up: run `magic drop setup`"),
        }
    }
}

/// `[::]` (dual stack), else `0.0.0.0`.
fn listen(port: u16) -> Result<TcpListener> {
    // std cannot clear IPV6_V6ONLY, so the system default decides.
    let v6_only =
        std::fs::read_to_string("/proc/sys/net/ipv6/bindv6only").is_ok_and(|s| s.trim() == "1");
    if !v6_only && let Ok(listener) = TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)) {
        return Ok(listener);
    }
    TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
        .with_context(|| format!("cannot listen on port {port}"))
}

fn cmd_run(env: &Env) -> Result<()> {
    let config = env.config();
    env.set_up()?;
    let tls = tls::server_config(&env.paths).context("run `magic drop setup`")?;
    let ca_der = std::fs::read(env.paths.ca()).context("cannot read ca.der")?;
    let dir = env.drop_dir(&config);
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let listener = listen(config.port)?;
    eprintln!(
        "magic drop: listening on port {}, saving to {}",
        config.port,
        dir.display()
    );
    let ctx = server::Ctx {
        dir,
        max_bytes: config.max_mb * 1024 * 1024,
        auth_file: env.paths.auth(),
        ca_der,
        notify: config.notify,
    };
    server::serve(listener, tls, ctx)
}

fn cmd_setup(env: &Env, args: &[String]) -> Result<()> {
    let (mut hosts, mut force) = (Vec::new(), false);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--force" => force = true,
            "--host" => hosts.push(
                args.next()
                    .ok_or_else(|| usage("--host needs a name or IP address"))?
                    .clone(),
            ),
            other => return Err(usage(format!("unknown argument {other:?}"))),
        }
    }
    let wanted = setup::wanted(&hosts).map_err(usage)?;
    setup::setup(&env.paths, env.config().port, &wanted, force)
}

fn cmd_install(env: &Env, args: &[String]) -> Result<()> {
    if let Some(other) = args.iter().find(|a| *a != "--force") {
        return Err(usage(format!("unknown argument {other:?}")));
    }
    let force = !args.is_empty();
    let config = env.config();
    env.set_up()?;
    need_systemctl()?;
    let user = std::env::var("USER").unwrap_or_default();
    let linger = Command::new("loginctl")
        .args(["show-user", &user, "-p", "Linger"])
        .output()
        .is_ok_and(|o| common::linger_enabled(&String::from_utf8_lossy(&o.stdout)));
    if !linger {
        eprintln!(
            "warning: lingering is off, so drop stops when you log out. Enable: sudo loginctl enable-linger {user}"
        );
    }
    let exe = std::env::current_exe()?;
    let dir = env.drop_dir(&config);
    let text = unit::unit_text(&exe, &dir, &env.paths.state)?;
    let path = common::unit_dir().join(UNIT);
    // `ReadWritePaths` must exist when the unit starts.
    for dir in [&dir, &env.paths.state] {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    match std::fs::read_to_string(&path) {
        Ok(old) if old == text => {}
        Ok(_) if !force => bail!(
            "{} exists and differs; use --force to overwrite",
            path.display()
        ),
        _ => {
            std::fs::create_dir_all(common::unit_dir())?;
            std::fs::write(&path, &text)
                .with_context(|| format!("cannot write {}", path.display()))?;
            eprintln!("wrote {}", path.display());
        }
    }
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--now", UNIT])?;
    // `enable --now` leaves a running unit alone, with its old folder.
    systemctl(&["try-restart", UNIT])?;
    eprintln!("enabled {UNIT}; logs: journalctl --user -u {UNIT} -f");
    Ok(())
}

fn need_systemctl() -> Result<()> {
    if !common::have("systemctl") {
        bail!("systemctl not found: systemd user units are unavailable here");
    }
    Ok(())
}

fn systemctl(args: &[&str]) -> Result<()> {
    if !common::systemctl(args)? {
        bail!("systemctl --user {} failed", args.join(" "));
    }
    Ok(())
}

fn cmd_uninstall() -> Result<()> {
    need_systemctl()?;
    let path = common::unit_dir().join(UNIT);
    if !path.exists() {
        eprintln!("{UNIT} is not installed");
        return Ok(());
    }
    systemctl(&["disable", "--now", UNIT])?;
    std::fs::remove_file(&path).with_context(|| format!("cannot remove {}", path.display()))?;
    systemctl(&["daemon-reload"])?;
    eprintln!("removed {}", path.display());
    Ok(())
}

fn unit_state() -> String {
    if !common::unit_dir().join(UNIT).exists() {
        return "not installed".into();
    }
    Command::new("systemctl")
        .args(["--user", "is-active", UNIT])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "unknown".into())
}

fn cmd_status(env: &Env) -> Result<()> {
    let config = env.config();
    let names = tls::names(&env.paths).ok();
    match &names {
        Some(names) => println!("names: {}", names.join(", ")),
        None => println!("names: none (run `magic drop setup`)"),
    }
    println!("port: {}", config.port);
    println!("dir: {}", env.drop_dir(&config).display());
    match tls::expires(&env.paths) {
        Ok(end) => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let works = || {
                env.set_up()
                    .is_ok_and(|names| tls::valid(&env.paths, &names))
            };
            match end.checked_sub(now) {
                None => println!("certificate: expired (run `magic drop setup`)"),
                Some(left) if works() => {
                    println!("certificate: expires in {} days", left / 86_400);
                }
                Some(_) => println!(
                    "certificate: broken, a state file is missing or does not match \
                     (run `magic drop setup`)"
                ),
            }
        }
        Err(_) => println!("certificate: none"),
    }
    println!("unit: {UNIT}: {}", unit_state());
    Ok(())
}

fn cmd_config(env: &Env) -> Result<()> {
    let c = env.config();
    println!("# {}", env.config.display());
    println!("dir = {}", toml::Value::String(c.dir));
    println!("port = {}", c.port);
    println!("max_mb = {}", c.max_mb);
    println!("notify = {}", c.notify);
    Ok(())
}

fn dispatch(args: &[String]) -> Result<()> {
    if args.iter().any(|a| matches!(a.as_str(), "-h" | "--help"))
        || args.first().is_some_and(|a| a == "help")
    {
        println!("{USAGE}");
        return Ok(());
    }
    let command = args.first().map_or("run", String::as_str);
    let rest = args.get(1..).unwrap_or_default();
    let bare = || match rest.first() {
        None => Env::new(),
        Some(extra) => Err(usage(format!("unexpected argument {extra:?}"))),
    };
    match command {
        "run" => cmd_run(&bare()?),
        "setup" => cmd_setup(&Env::new()?, rest),
        "key" => {
            let env = bare()?;
            env.set_up()?;
            setup::key(&env.paths)
        }
        "install" => cmd_install(&Env::new()?, rest),
        "uninstall" => {
            bare()?;
            cmd_uninstall()
        }
        "status" => cmd_status(&bare()?),
        "config" => cmd_config(&bare()?),
        other => Err(usage(format!("unknown command {other:?}"))),
    }
}

pub fn run(args: Vec<String>) -> Result<()> {
    match dispatch(&args) {
        Err(e) if e.is::<Usage>() => {
            eprintln!("magic drop: {e}");
            std::process::exit(2);
        }
        other => other,
    }
}
