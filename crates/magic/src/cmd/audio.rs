//! `magic audio` (`au`): choose speakers and microphone. Every choice is remembered as an order of
//! devices; `watch` uses it when devices come and go.

mod bluetooth;
mod pactl;
mod rank;
mod watch;

use crate::cmd::common::{self, usage_error};
use crate::tui::{self, Screen, Tty};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use pactl::{Device, Dir, Headset, Kind, Snapshot};
use rank::Ranks;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::text::{Line, Span};
use std::io::IsTerminal;
use std::time::{Duration, Instant};

const STATE: &str = "audio.json";
const TARGET: &str = "default.target";

#[derive(Parser)]
#[command(
    name = "magic audio",
    about = "Choose speakers and microphone (alias: au). Without a command: a picker",
    after_help = "DEVICE is a part of its name (airpods, hdmi).\n\
A choice moves the running sound over and is remembered: the device you picked comes back when \
you plug it in, and the next best takes over when you unplug it. New headphones are used at \
once, a monitor's speakers and new microphones only after you picked them. `au install` does \
this in the background.\n\
Exit: 0 ok, 1 error, 2 usage."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Sub>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Call {
    On,
    Off,
    Toggle,
}

#[derive(Subcommand)]
enum Sub {
    /// Show the devices
    #[command(visible_alias = "list")]
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Hear sound on this device
    Out { device: String },
    /// Speak into this device
    In { device: String },
    /// Hear sound on the next device
    Next,
    /// Set the volume: 40, +5 or -5
    Vol {
        #[arg(allow_hyphen_values = true)]
        level: String,
        /// Of the microphone
        #[arg(long)]
        mic: bool,
    },
    /// Mute or unmute
    Mute {
        /// The microphone
        #[arg(long)]
        mic: bool,
    },
    /// Bluetooth headset: use its microphone (on), or good sound without it (off)
    Call {
        #[arg(default_value = "toggle")]
        to: Call,
    },
    /// Bluetooth headset: connect it and use it for sound and microphone; connected: disconnect it
    Connect {
        /// Part of its name (airpods); needed only if several are paired
        name: Option<String>,
        /// Good sound, without its microphone
        #[arg(long)]
        music: bool,
    },
    /// Use the right device whenever devices come and go
    Watch,
    /// Run `watch` in the background from login on (systemd user unit)
    Install,
    /// Remove that again
    Uninstall,
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = Cli::parse_from(std::iter::once("magic audio".to_string()).chain(args));
    let Some(cmd) = cli.cmd else {
        return if std::io::stdout().is_terminal() {
            pick()
        } else {
            status(false)
        };
    };
    match cmd {
        Sub::Status { json } => status(json),
        Sub::Out { device } => choose_by_name(Dir::Out, &device),
        Sub::In { device } => choose_by_name(Dir::In, &device),
        Sub::Next => {
            let s = pactl::snapshot()?;
            let v = &s.outputs;
            let at = v.iter().position(|d| d.active).map_or(0, |i| i + 1);
            let d = v.get(at % v.len().max(1)).context("no output device")?;
            choose(&s, Dir::Out, d)?;
            println!("{}", d.label);
            Ok(())
        }
        Sub::Vol { level, mic } => {
            let (s, dir) = (pactl::snapshot()?, dir(mic));
            let d = active(&s, dir)?;
            let Some(v) = volume(&level, d.volume) else {
                usage_error("au", "the volume is 0 to 150, or a step such as +5 or -5");
            };
            pactl::set_volume(dir, d, v)?;
            println!("{} {v}%", d.label);
            Ok(())
        }
        Sub::Mute { mic } => {
            let (s, dir) = (pactl::snapshot()?, dir(mic));
            let d = active(&s, dir)?;
            pactl::set_mute(dir, d, !d.muted)?;
            println!("{} {}", d.label, if d.muted { "on" } else { "muted" });
            Ok(())
        }
        Sub::Call { to } => {
            let h = headset()?;
            let on = match to {
                Call::On => true,
                Call::Off => false,
                Call::Toggle => !h.in_call(),
            };
            println!("{}", call(&h, on)?);
            Ok(())
        }
        Sub::Connect { name, music } => {
            // A key has no terminal that would show it.
            let tty = std::io::stdout().is_terminal();
            let tell = |text: &str| {
                println!("{text}");
                if !tty {
                    common::notify("audio", text);
                }
            };
            let done = connect(name.as_deref(), music, &tell);
            if let (Err(e), false) = (&done, tty) {
                common::notify("audio", &format!("{e:#}"));
            }
            done
        }
        Sub::Watch => watch::run(),
        Sub::Install => common::install_watch("audio", TARGET),
        Sub::Uninstall => common::uninstall_watch("audio"),
    }
}

fn dir(mic: bool) -> Dir {
    if mic { Dir::In } else { Dir::Out }
}

fn word(d: Dir) -> &'static str {
    match d {
        Dir::Out => "output:",
        Dir::In => "input: ",
    }
}

/// Whether `au` can read this as its memory.
pub fn check(text: &str) -> serde_json::Result<()> {
    serde_json::from_str::<Ranks>(text).map(|_| ())
}

fn ranks() -> Result<Ranks> {
    common::read_state(STATE)
}

fn save(r: &Ranks) -> Result<()> {
    common::write_state(STATE, r)
}

fn side(r: &mut Ranks, d: Dir) -> &mut Vec<String> {
    match d {
        Dir::Out => &mut r.outputs,
        Dir::In => &mut r.inputs,
    }
}

fn active(s: &Snapshot, d: Dir) -> Result<&Device> {
    let what = if d == Dir::Out {
        "output"
    } else {
        "microphone"
    };
    let hit = s.of(d).iter().find(|x| x.active);
    hit.with_context(|| format!("no {what} is in use"))
}

/// Steps stop at 100; more has to be asked for.
fn volume(level: &str, now: u32) -> Option<u32> {
    let t = level.trim_end_matches('%');
    if let Some(up) = t.strip_prefix('+') {
        return Some(now.saturating_add(up.parse().ok()?).min(now.max(100)));
    }
    if let Some(down) = t.strip_prefix('-') {
        return Some(now.saturating_sub(down.parse().ok()?));
    }
    t.parse().ok().filter(|v| *v <= 150)
}

fn find<'a>(v: &'a [Device], q: &str) -> Result<&'a Device, String> {
    if let Some(d) = v
        .iter()
        .find(|d| d.name == q || d.label.eq_ignore_ascii_case(q))
    {
        return Ok(d);
    }
    let ql = q.to_lowercase();
    let hits: Vec<&Device> = v
        .iter()
        .filter(|d| d.label.to_lowercase().contains(&ql) || d.name.to_lowercase().contains(&ql))
        .collect();
    let names = |v: &[&Device]| {
        let l: Vec<&str> = v.iter().map(|d| d.label.as_str()).collect();
        l.join(", ")
    };
    match hits[..] {
        [d] => Ok(d),
        [] => Err(format!(
            "no device {q:?}; there are: {}",
            names(&v.iter().collect::<Vec<_>>())
        )),
        _ => Err(format!("{q:?} fits several devices: {}", names(&hits))),
    }
}

/// Uses `d` and remembers that it was chosen over the other connected ones.
fn choose(s: &Snapshot, dir: Dir, d: &Device) -> Result<()> {
    // First the order: `watch` sees the new default at once.
    let mut r = ranks()?;
    let list = side(&mut r, dir);
    let now = s.of(dir).iter().find(|d| d.active).map(|d| d.id.as_str());
    rank::meet(list, s.of(dir), now, false, dir == Dir::Out);
    rank::pick(list, s.of(dir), &d.id);
    save(&r)?;
    pactl::use_device(dir, d)
}

fn choose_by_name(dir: Dir, q: &str) -> Result<()> {
    let s = pactl::snapshot()?;
    let d = find(s.of(dir), q).unwrap_or_else(|e| usage_error("au", &e));
    choose(&s, dir, d)?;
    println!("{} {}", word(dir), d.label);
    Ok(())
}

/// The headset in use, else any.
fn headset() -> Result<Headset> {
    let all = pactl::headsets(&pactl::list("cards")?);
    let s = pactl::snapshot()?;
    let used = |h: &&Headset| {
        let id = format!("bluez_output.{}", h.id);
        s.outputs.iter().any(|d| d.active && d.id == id)
    };
    let hit = all.iter().find(used).or(all.first());
    hit.cloned().context("no Bluetooth headset is connected")
}

/// Waits for a device: a profile takes a moment to bring its own.
fn wait_for(dir: Dir, id: &str) -> Result<(Snapshot, Device)> {
    let end = Instant::now() + Duration::from_secs(6);
    loop {
        let s = pactl::snapshot()?;
        if let Some(d) = s.of(dir).iter().find(|d| d.id == id).cloned() {
            return Ok((s, d));
        }
        if Instant::now() > end {
            bail!("the headset did not answer");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn call(h: &Headset, on: bool) -> Result<String> {
    let profile = if on { &h.call } else { &h.music };
    let Some(profile) = profile else {
        bail!(
            "{} has no {} mode",
            h.label,
            if on { "call" } else { "music" }
        );
    };
    let (out, mic) = (
        format!("bluez_output.{}", h.id),
        format!("bluez_input.{}", h.id),
    );
    if !on {
        // Another microphone first, or its use would bring the call mode back.
        let s = pactl::snapshot()?;
        let mut r = ranks()?;
        rank::meet(&mut r.inputs, &s.inputs, None, false, false);
        rank::demote(&mut r.inputs, &mic);
        save(&r)?;
        if let Some(d) = rank::best(&r.inputs, &s.inputs).filter(|d| d.id != mic) {
            pactl::use_device(Dir::In, d)?;
        }
    }
    pactl::set_profile(&h.card, profile)?;
    let (s, d) = wait_for(Dir::Out, &out)?;
    choose(&s, Dir::Out, &d)?;
    if on {
        let (s, d) = wait_for(Dir::In, &mic)?;
        choose(&s, Dir::In, &d)?;
        return Ok(format!("{}: call (its microphone is on)", h.label));
    }
    Ok(format!(
        "{}: music (good sound, its microphone is off)",
        h.label
    ))
}

fn connect(name: Option<&str>, music: bool, tell: &dyn Fn(&str)) -> Result<()> {
    let all = bluetooth::paired()?;
    let d = match bluetooth::choose(&all, name) {
        Ok(d) => d,
        Err(e) if std::io::stdout().is_terminal() => usage_error("au", &e),
        Err(e) => bail!(e),
    };
    if d.connected {
        bluetooth::disconnect(d)?;
        tell(&format!("{} disconnected", d.name));
        return Ok(());
    }
    tell(&format!("Connecting {}…", d.name));
    bluetooth::connect(d)?;
    // The sound server needs a moment to see it.
    let card = format!("bluez_card.{}", d.address.replace(':', "_"));
    let end = Instant::now() + Duration::from_secs(8);
    let h = loop {
        let all = pactl::headsets(&pactl::list("cards")?);
        if let Some(h) = all.into_iter().find(|h| h.card == card) {
            break h;
        }
        if Instant::now() > end {
            bail!("{} is connected, but brings no sound", d.name);
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    tell(&call(&h, !music && h.call.is_some())?);
    Ok(())
}

fn state(d: &Device) -> String {
    if d.muted {
        "muted".into()
    } else {
        format!("{}%", d.volume)
    }
}

fn status(json: bool) -> Result<()> {
    let s = pactl::snapshot()?;
    if json {
        let v = serde_json::json!({ "outputs": s.outputs, "inputs": s.inputs });
        println!("{v}");
        return Ok(());
    }
    for (title, v) in [("outputs", &s.outputs), ("inputs", &s.inputs)] {
        println!("{title}");
        for d in v {
            let mark = if d.active { "●" } else { " " };
            println!("  {mark} {}  {}", d.label, state(d));
        }
        if v.is_empty() {
            println!("    none");
        }
    }
    Ok(())
}

fn rows(s: &Snapshot) -> Vec<(Dir, &Device)> {
    let out = s.outputs.iter().map(|d| (Dir::Out, d));
    out.chain(s.inputs.iter().map(|d| (Dir::In, d))).collect()
}

fn screen(pal: &tui::Palette, s: &Snapshot, sel: usize, note: &str) -> Screen {
    let mut lines = Vec::new();
    let mut last = None;
    for (i, (dir, d)) in rows(s).into_iter().enumerate() {
        if last != Some(dir) {
            if last.is_some() {
                lines.push(Line::default());
            }
            let title = if dir == Dir::Out { "  hear" } else { "  speak" };
            lines.push(Line::from(Span::styled(title, pal.muted)));
            last = Some(dir);
        }
        let mark = if d.active { "●" } else { " " };
        let text = format!("{mark} {}", d.label);
        lines.push(tui::row_line(
            pal,
            &text,
            &format!("  {}", state(d)),
            i == sel,
        ));
    }
    if !note.is_empty() {
        lines.extend([
            Line::default(),
            Line::from(Span::styled(format!("  {note}"), pal.bold)),
        ]);
    }
    let bt = s.outputs.iter().any(|d| d.kind == Kind::Bluetooth);
    let call = if bt { "  c call/music" } else { "" };
    Screen {
        header: Line::from(Span::styled("  audio", pal.bold)),
        rows: lines,
        footer: format!("  ↑↓ enter use  ←→ volume  m mute{call}  q quit"),
        cursor: None,
    }
}

fn pick() -> Result<()> {
    let mut s = pactl::snapshot()?;
    if rows(&s).is_empty() {
        bail!("no sound device found");
    }
    let mut sel = rows(&s).iter().position(|r| r.1.active).unwrap_or(0);
    let mut note = String::new();
    let mut tty = Tty::open()?;
    loop {
        tty.draw(&screen(&tty.pal, &s, sel, &note))?;
        // Devices come and go while this is open.
        if event::poll(Duration::from_secs(1))?
            && let Event::Key(k) = event::read()?
            && k.kind == KeyEventKind::Press
        {
            if tui::is_ctrl(&k, 'c') {
                return Ok(());
            }
            let list = rows(&s);
            let row = list.get(sel).copied();
            let done = match (k.code, row) {
                (KeyCode::Esc | KeyCode::Char('q'), _) => return Ok(()),
                (KeyCode::Up | KeyCode::Char('k'), _) => {
                    sel = sel.saturating_sub(1);
                    continue;
                }
                (KeyCode::Down | KeyCode::Char('j'), _) => {
                    sel = (sel + 1).min(list.len().saturating_sub(1));
                    continue;
                }
                (KeyCode::Enter, Some((dir, d))) => choose(&s, dir, d),
                (KeyCode::Left | KeyCode::Right, Some((dir, d))) => {
                    let step = if k.code == KeyCode::Left { "-5" } else { "+5" };
                    pactl::set_volume(dir, d, volume(step, d.volume).unwrap_or(d.volume))
                }
                (KeyCode::Char('m'), Some((dir, d))) => pactl::set_mute(dir, d, !d.muted),
                (KeyCode::Char('c'), _) => headset()
                    .and_then(|h| call(&h, !h.in_call()))
                    .map(|t| note = t),
                _ => continue,
            };
            match done {
                Err(e) => note = format!("{e:#}"),
                Ok(()) if k.code != KeyCode::Char('c') => note.clear(),
                Ok(()) => {}
            }
        }
        // The selection stays on its device.
        let at = rows(&s).get(sel).map(|(d, x)| (*d, x.id.clone()));
        s = pactl::snapshot()?;
        let list = rows(&s);
        let same = |(d, id): (Dir, String)| list.iter().position(|(e, x)| *e == d && x.id == id);
        sel = at
            .and_then(same)
            .unwrap_or(sel.min(list.len().saturating_sub(1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes() {
        assert_eq!(volume("40", 10), Some(40));
        assert_eq!(volume("+5", 98), Some(100));
        assert_eq!(volume("+5", 120), Some(120));
        assert_eq!(volume("-5%", 3), Some(0));
        assert_eq!(volume("151", 0), None);
        assert_eq!(volume("loud", 0), None);
        assert_eq!(volume("+-5", 50), None);
    }

    #[test]
    fn finds_devices() {
        let d = |n: &str, l: &str| Device {
            name: n.into(),
            label: l.into(),
            ..Device::default()
        };
        let v = [
            d("a", "AirPods Pro"),
            d("b", "Dell HDMI"),
            d("c", "Dell USB"),
        ];
        assert_eq!(find(&v, "airpods").unwrap().name, "a");
        assert_eq!(find(&v, "b").unwrap().name, "b");
        assert!(find(&v, "dell").unwrap_err().contains("several"));
        assert!(find(&v, "x").unwrap_err().contains("AirPods Pro, Dell"));
    }
}
