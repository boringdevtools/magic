//! `magic tunnel`: a public https address for a port of this computer, through a small relay in
//! the owner's own Fly.io account that cannot read what goes through. Design and decisions: `docs/plans/tunnel-plan.md`.

mod cert;
mod client;
pub mod config;
mod headers;
mod keys;
mod proto;
mod relay;
mod site;

use std::io::{IsTerminal, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use zeroize::Zeroizing;

use super::common;
use super::drive::{Coded, coded};
use client::{Job, Refused, Relay};
use config::Config;
use headers::{PARAM, Site};
use keys::{Age, Keys};
use site::Door;

const USAGE: &str = "usage: magic tunnel <port>              share localhost:<port>, until Ctrl+C
       magic tunnel http 127.0.0.1:<port>   the same

  --name NAME      a fixed address NAME.tunnel.<domain>; such a name can be guessed,
                   so visitors need the key in the link (see --open)
  --lock           the same key for a random address
  --open           no key, also with --name (for webhooks)
  --for TIME       end by itself: 30m, 2h
  --keep-host      the app sees the public host name instead of localhost:<port>
  --json           print {\"url\": …} and no requests
  --while-stdin    end when stdin is closed (for programs that start this)

       magic tunnel setup --domain DOMAIN [--region fra] [--org personal] [--new-token] [--yes]
                   put the relay into your Fly.io account (again after an update)
       magic tunnel status                  does the relay answer? how old is the certificate?
       magic tunnel renew                   a new certificate now (else it comes by itself)
       magic tunnel remove [--yes]          take the relay and its DNS records away

Without --name the address is random and new each time: only who has the link finds it.
Everything is encrypted between the visitor and this computer; the relay has no key.
Config: $XDG_CONFIG_HOME/magic/tunnel.toml (domain). The keys are the ee file `tunnel`.
Exit: 0 ended, 1 error, 2 usage, 3 not set up or locked.";

#[derive(Debug, Default, PartialEq)]
struct Share {
    port: u16,
    name: Option<String>,
    locked: bool,
    lasts: Option<Duration>,
    keep_host: bool,
    json: bool,
    while_stdin: bool,
}

#[derive(Debug, PartialEq)]
enum Action {
    Help,
    Share(Share),
    Setup {
        domain: Option<String>,
        region: String,
        org: String,
        new_token: bool,
        yes: bool,
    },
    Status,
    Renew,
    Remove {
        yes: bool,
    },
}

/// The port of `3000`, `:3000`, `localhost:3000`, `127.0.0.1:3000`, `http://localhost:3000`.
/// Only this computer: a tunnel must never lead to other machines of the network.
fn port_of(s: &str) -> Result<u16, String> {
    let rest = s.strip_prefix("http://").unwrap_or(s);
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h, p),
        None => ("", rest),
    };
    if !matches!(host, "" | "localhost" | "127.0.0.1" | "[::1]") {
        return Err(format!("{s}: only ports of this computer can be shared"));
    }
    match port.parse() {
        Ok(p) if p > 0 => Ok(p),
        _ => Err(format!("{s}: expected a port, such as 3000")),
    }
}

fn name_ok(s: &str) -> bool {
    (1..=56).contains(&s.len())
        && s != "relay"
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn parse(args: &[String]) -> Result<Action, String> {
    let mut it = args.iter().map(String::as_str).peekable();
    let Some(first) = it.peek().copied() else {
        return Ok(Action::Help);
    };
    if args.iter().any(|a| a == "-h" || a == "--help") || first == "help" {
        return Ok(Action::Help);
    }
    fn value<'a>(it: &mut impl Iterator<Item = &'a str>, flag: &str) -> Result<String, String> {
        it.next()
            .map(Into::into)
            .ok_or(format!("{flag} needs a value"))
    }
    let (mut yes, mut new_token, mut domain) = (false, false, None);
    let (mut region, mut org) = ("fra".to_owned(), "personal".to_owned());
    match first {
        "setup" | "status" | "renew" | "remove" => {
            it.next();
            while let Some(a) = it.next() {
                match a {
                    "--yes" if matches!(first, "setup" | "remove") => yes = true,
                    "--region" | "--org" if first == "setup" => {
                        let v = value(&mut it, a)?;
                        if !name_ok(&v) {
                            return Err(format!("{a} {v}: expected a short name"));
                        }
                        *(if a == "--org" { &mut org } else { &mut region }) = v;
                    }
                    "--new-token" if first == "setup" => new_token = true,
                    "--domain" if first == "setup" => {
                        let d = value(&mut it, a)?.to_ascii_lowercase();
                        if !config::domain_ok(&d) {
                            return Err(format!("{d}: not a domain"));
                        }
                        domain = Some(d);
                    }
                    _ => return Err(format!("unknown argument {a}")),
                }
            }
            return Ok(match first {
                "setup" => Action::Setup {
                    domain,
                    region,
                    org,
                    new_token,
                    yes,
                },
                "status" => Action::Status,
                "renew" => Action::Renew,
                _ => Action::Remove { yes },
            });
        }
        "http" => {
            it.next();
        }
        _ => {}
    }
    let mut s = Share::default();
    let (mut lock, mut open, mut target) = (false, false, None);
    while let Some(a) = it.next() {
        match a {
            "--name" => {
                let n = value(&mut it, a)?;
                if !name_ok(&n) {
                    return Err(format!("{n}: a name has a-z, 0-9 and -, at most 56"));
                }
                s.name = Some(n);
            }
            "--lock" => lock = true,
            "--open" => open = true,
            "--for" => {
                let t = value(&mut it, a)?;
                let d = common::parse_secs(&t).map_err(|e| e.to_string())?;
                if d.is_zero() {
                    return Err("--for needs more than 0".into());
                }
                s.lasts = Some(d);
            }
            "--keep-host" => s.keep_host = true,
            "--json" => s.json = true,
            "--while-stdin" => s.while_stdin = true,
            _ if a.starts_with('-') => return Err(format!("unknown argument {a}")),
            _ if target.is_some() => return Err(format!("one port only, not also {a}")),
            _ => target = Some(port_of(a)?),
        }
    }
    if lock && open {
        return Err("--lock and --open exclude each other".into());
    }
    s.port = target.ok_or("which port?")?;
    s.locked = lock || (s.name.is_some() && !open);
    Ok(Action::Share(s))
}

pub fn run(args: Vec<String>) -> Result<()> {
    let action = parse(&args).unwrap_or_else(|e| common::usage_error("magic tunnel", &e));
    let done = match action {
        Action::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Action::Share(s) => share(s),
        Action::Setup {
            domain,
            region,
            org,
            new_token,
            yes,
        } => setup(domain, region, org, new_token, yes),
        Action::Status => status(),
        Action::Renew => renew(),
        Action::Remove { yes } => remove(yes),
    };
    if let Err(c) = done {
        eprintln!("magic tunnel: {c}");
        std::process::exit(c.code);
    }
    Ok(())
}

pub fn config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    base.join("magic/tunnel.toml")
}

fn load() -> Config {
    let (c, problems) = config::parse(&std::fs::read_to_string(config_path()).unwrap_or_default());
    for p in problems {
        eprintln!("{p}");
    }
    c
}

fn domain() -> Result<String, Coded> {
    match load().domain {
        d if d.is_empty() => Err(coded(
            3,
            "not set up: run `magic tunnel setup --domain example.com` with a domain whose DNS is at Cloudflare",
        )),
        d => Ok(d),
    }
}

pub(crate) fn random_hex(bytes: usize) -> String {
    let mut b = Zeroizing::new(vec![0u8; bytes]);
    getrandom::fill(&mut b).expect("system randomness");
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// 80 random bits that are easy to read: 16 of 32 letters and digits.
fn random_word() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("system randomness");
    b.iter()
        .map(|b| char::from(b"abcdefghijkmnpqrstuvwxyz23456789"[usize::from(b % 32)]))
        .collect()
}

/// `MAGIC_TUNNEL_RELAY=127.0.0.1:8787`: a relay on this computer, for tests.
fn test_relay() -> Result<Option<SocketAddr>, Coded> {
    match std::env::var("MAGIC_TUNNEL_RELAY") {
        Ok(v) if !v.is_empty() => match v.parse::<SocketAddr>() {
            Ok(a) if a.ip().is_loopback() => Ok(Some(a)),
            _ => Err(coded(2, "MAGIC_TUNNEL_RELAY: expected 127.0.0.1:<port>")),
        },
        _ => Ok(None),
    }
}

fn relay_at(domain: &str, local: Option<SocketAddr>, keys: &Keys) -> Relay {
    Relay {
        host: format!("relay.{}", relay::zone(domain)),
        local,
        token: Arc::new(keys.token.clone()),
        cert: keys.relay_cert.clone().into(),
    }
}

/// The keys, with a certificate that still counts. One that ends soon is replaced while the
/// tunnel is open, for the next time.
fn usable_keys(domain: &str) -> Result<Keys, Coded> {
    let (mut keys, from_file) = Keys::complete()?;
    match keys.age() {
        Age::Due if from_file => {
            let (domain, mut keys) = (domain.to_owned(), keys.clone());
            std::thread::spawn(move || {
                if let Err(e) = relay::renew(&domain, &mut keys, false) {
                    eprintln!(
                        "magic tunnel: the certificate ends soon ({e}): run `magic tunnel renew`"
                    );
                }
            });
        }
        Age::Over if from_file => {
            eprintln!("The certificate has ended, getting a new one…");
            relay::renew(domain, &mut keys, std::io::stderr().is_terminal())?;
        }
        _ => {}
    }
    Ok(keys)
}

fn share(s: Share) -> Result<(), Coded> {
    let local = test_relay()?;
    // The domain first: without it the keys are no use and ee need not ask.
    let domain = match local {
        Some(_) => "localhost".into(),
        None => domain()?,
    };
    let keys = usable_keys(&domain)?;
    let tls = keys
        .server_config()
        .map_err(|e| coded(1, format!("the certificate is not usable: {e}")))?;
    let name = s.name.clone().unwrap_or_else(random_word);
    let port = local.map_or(String::new(), |a| format!(":{}", a.port()));
    let public = format!("https://{name}.{}{port}", relay::zone(&domain));
    let key = s.locked.then(|| Zeroizing::new(random_word()));
    let url = match &key {
        Some(k) => format!("{public}/?{PARAM}={}", k.as_str()),
        None => public.clone(),
    };
    let job = Job {
        relay: relay_at(&domain, local, &keys),
        name,
        run: random_hex(16),
        door: Arc::new(Door {
            tls,
            site: Site {
                local: format!("localhost:{}", s.port),
                public,
                keep_host: s.keep_host,
            },
            port: s.port,
            key,
            log: !s.json,
            room: Arc::new(tokio::sync::Semaphore::new(site::MAX_REQUESTS)),
        }),
    };
    runtime()?.block_on(async {
        tokio::select! {
            r = hold(&job, &url, &s) => r,
            r = ended(&s) => r,
        }
    })
    // Leaving `block_on` closes the socket: the relay forgets the name at once.
}

fn runtime() -> Result<tokio::runtime::Runtime, Coded> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| coded(1, e.to_string()))
}

/// Connects, says the address once, and connects again whenever the connection is lost.
async fn hold(job: &Job, url: &str, s: &Share) -> Result<(), Coded> {
    let mut ws = match client::connect(job).await {
        Ok(ws) => ws,
        Err(Refused::Final(e) | Refused::Later(e)) => return Err(coded(1, e)),
    };
    say(url, s).map_err(|e| coded(1, e.to_string()))?;
    loop {
        let why = client::serve(job, ws).await;
        if !s.json {
            eprintln!("Connection lost ({why}), connecting again…");
        }
        let mut pause = Duration::from_millis(500);
        ws = loop {
            match client::connect(job).await {
                Ok(ws) => break ws,
                Err(Refused::Final(e)) => return Err(coded(1, e)),
                Err(Refused::Later(_)) => tokio::time::sleep(pause).await,
            }
            pause = (pause * 2).min(Duration::from_secs(20));
        };
        if !s.json {
            eprintln!("Connected again.");
        }
    }
}

fn say(url: &str, s: &Share) -> std::io::Result<()> {
    let mut out = std::io::stdout();
    if s.json {
        writeln!(out, "{}", serde_json::json!({ "url": url }))?;
        return out.flush();
    }
    writeln!(out, "{url}")?;
    out.flush()?;
    let who = if s.locked {
        "Only who has the whole link gets in."
    } else if s.name.is_some() {
        "Open to everyone, and the name can be guessed."
    } else {
        "Who has this link gets in."
    };
    eprintln!("Shares localhost:{}. {who} Ctrl+C ends it.", s.port);
    Ok(())
}

/// The reasons to stop that are no error.
async fn ended(s: &Share) -> Result<(), Coded> {
    use tokio::signal::unix::{SignalKind, signal};
    let on = |k| signal(k).map_err(|e| coded(1, e.to_string()));
    let (mut int, mut term, mut hup) = (
        on(SignalKind::interrupt())?,
        on(SignalKind::terminate())?,
        on(SignalKind::hangup())?,
    );
    let time = async {
        match s.lasts {
            Some(d) => tokio::time::sleep(d).await,
            None => std::future::pending().await,
        }
    };
    let (gone, closed) = tokio::sync::oneshot::channel::<()>();
    if s.while_stdin {
        // A thread of its own: a blocking read would keep the runtime from ending.
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            let _ = gone.send(());
        });
    } else {
        std::mem::forget(gone);
    }
    tokio::select! {
        _ = int.recv() => {}
        _ = term.recv() => {}
        _ = hup.recv() => {}
        _ = closed => {}
        () = time => if !s.json { eprintln!("The time is up.") },
    }
    Ok(())
}

fn confirm(question: &str, yes: bool) -> Result<(), Coded> {
    if yes {
        return Ok(());
    }
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        return Err(coded(2, "no terminal to ask in; pass --yes"));
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    if matches!(line.trim(), "y" | "Y" | "yes") {
        Ok(())
    } else {
        Err(coded(2, "nothing changed"))
    }
}

/// Reads a line that the terminal does not show.
fn ask_hidden(question: &str) -> std::io::Result<String> {
    use nix::sys::termios::{LocalFlags, SetArg, tcgetattr, tcsetattr};
    eprint!("{question}");
    std::io::stderr().flush()?;
    let stdin = std::io::stdin();
    let before = tcgetattr(&stdin)?;
    let mut quiet = before.clone();
    quiet.local_flags.remove(LocalFlags::ECHO);
    tcsetattr(&stdin, SetArg::TCSAFLUSH, &quiet)?;
    let mut line = String::new();
    let read = stdin.read_line(&mut line);
    tcsetattr(&stdin, SetArg::TCSAFLUSH, &before)?;
    eprintln!();
    read.map(|_| line)
}

fn setup(
    domain: Option<String>,
    region: String,
    org: String,
    new_token: bool,
    yes: bool,
) -> Result<(), Coded> {
    let domain = match domain {
        Some(d) => d,
        None => self::domain()?,
    };
    let zone = relay::zone(&domain);
    eprintln!(
        "This creates or updates:
  at Fly.io       the app {} with one small machine in {region} and its own IPv4 address
                  (about 2 dollars a month for the address, up to about 2.20 for the machine)
  at Cloudflare   DNS records for *.{zone}, and one that lets only your account
                  get certificates for it
  Let's Encrypt   a certificate for *.{zone}; this accepts their terms,
                  https://letsencrypt.org/repository/
The keys stay in the ee file `tunnel`. The relay gets none that opens the traffic.",
        relay::app_name(&domain)
    );
    if new_token {
        eprintln!("The old token stops working, also on your other computers.");
    }
    confirm("Go on?", yes)?;
    let keys = relay::setup(&relay::Setup {
        domain: domain.clone(),
        region,
        org,
        new_token,
    })?;
    relay::save_domain(&config_path(), &domain)?;
    eprintln!("Waiting for the relay…");
    let relay = relay_at(&domain, test_relay()?, &keys);
    let began = std::time::Instant::now();
    while let Err(Refused::Final(e) | Refused::Later(e)) =
        runtime()?.block_on(client::status(&relay))
    {
        if began.elapsed() > Duration::from_secs(120) {
            return Err(coded(
                1,
                format!(
                    "the relay is uploaded but does not answer yet ({e}). A new address can take some minutes: try `magic tunnel status`."
                ),
            ));
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    eprintln!("Ready. Try: magic tunnel 3000");
    Ok(())
}

fn status() -> Result<(), Coded> {
    let domain = domain()?;
    let (keys, _) = Keys::complete()?;
    let relay = relay_at(&domain, test_relay()?, &keys);
    runtime()?
        .block_on(client::status(&relay))
        .map_err(|(Refused::Final(e) | Refused::Later(e))| coded(1, e))?;
    println!("The relay answers: {}", relay.host);
    println!(
        "{}",
        match keys.age() {
            Age::Fresh => "The certificate is good.",
            Age::Due => "The certificate ends soon; the next tunnel gets a new one.",
            Age::Over => "The certificate has ended; the next tunnel gets a new one.",
        }
    );
    Ok(())
}

fn renew() -> Result<(), Coded> {
    let domain = domain()?;
    let (mut keys, _) = Keys::complete()?;
    relay::renew(&domain, &mut keys, true)?;
    eprintln!("There is a new certificate.");
    Ok(())
}

fn remove(yes: bool) -> Result<(), Coded> {
    let domain = domain()?;
    confirm(
        &format!(
            "Delete the app {} at Fly.io and the DNS records that setup made for {}?",
            relay::app_name(&domain),
            relay::zone(&domain)
        ),
        yes,
    )?;
    relay::remove(&domain)?;
    relay::save_domain(&config_path(), "")?;
    eprintln!("Removed. The keys are still in ee: `ee rm tunnel` deletes them.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: &str) -> Result<Action, String> {
        parse(&line.split_whitespace().map(Into::into).collect::<Vec<_>>())
    }

    fn shared(line: &str) -> Share {
        match p(line) {
            Ok(Action::Share(s)) => s,
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn a_port_in_any_spelling() {
        for a in [
            "3000",
            ":3000",
            "http 3000",
            "localhost:3000",
            "http 127.0.0.1:3000",
            "http://localhost:3000/",
            "[::1]:3000",
        ] {
            assert_eq!(shared(a).port, 3000, "{a}");
        }
    }

    #[test]
    fn other_computers_cannot_be_shared() {
        for a in [
            "192.168.1.1:80",
            "http 10.0.0.1:3000",
            "example.com:80",
            "localhost.evil.org:80",
            "0.0.0.0:80",
            "http://localhost@evil.org:80",
            "0",
            "70000",
            "localhost",
            "",
            "3000 4000",
        ] {
            assert!(!matches!(p(a), Ok(Action::Share(_))), "{a}");
        }
    }

    #[test]
    fn a_name_that_can_be_guessed_is_locked() {
        assert!(!shared("3000").locked);
        assert!(shared("3000 --lock").locked);
        assert!(shared("3000 --name shop").locked);
        assert!(!shared("3000 --name shop --open").locked);
        assert!(p("3000 --lock --open").is_err());
    }

    #[test]
    fn names_fit_into_an_address() {
        let long = "a".repeat(57);
        for bad in ["relay", "-a", "a-", "A", "a.b", "a_b", long.as_str()] {
            assert!(p(&format!("3000 --name {bad}")).is_err(), "{bad}");
        }
        for _ in 0..50 {
            let w = random_word();
            assert!(name_ok(&w) && w.len() == 16, "{w}");
        }
    }

    #[test]
    fn the_other_commands() {
        assert_eq!(p(""), Ok(Action::Help));
        assert_eq!(p("status"), Ok(Action::Status));
        assert_eq!(p("remove --yes"), Ok(Action::Remove { yes: true }));
        assert_eq!(
            p("setup --domain Example.com --new-token"),
            Ok(Action::Setup {
                domain: Some("example.com".into()),
                region: "fra".into(),
                org: "personal".into(),
                new_token: true,
                yes: false
            })
        );
        assert_eq!(p("renew"), Ok(Action::Renew));
        assert!(p("setup --domain a.com --region ../x").is_err());
        assert!(p("setup --domain nope").is_err());
        assert!(p("status --yes").is_err());
        assert!(shared("3000 --for 2h").lasts == Some(Duration::from_secs(7200)));
        assert!(p("3000 --for 0").is_err());
    }
}
