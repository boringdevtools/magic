//! `magic monitors` (`mon`): arrange monitors, and get the same arrangement back whenever the same
//! monitors are connected. `watch` does that on hotplug, at login and after a config reload.

mod backend;
mod layout;
mod watch;

use crate::cmd::common::{self, usage_error};
use crate::tui::{self, Screen, Tty};
use anyhow::{Result, bail};
use backend::Backend;
use clap::{Parser, Subcommand};
use layout::{Memory, Mode, Monitor, Side};
use ratatui::crossterm::event::KeyCode;
use ratatui::text::{Line, Span};
use std::io::{IsTerminal, Write};
use std::time::{Duration, Instant};

const STATE: &str = "monitors.json";
/// systemd stops it with the desktop.
const TARGET: &str = "graphical-session.target";

#[derive(Parser)]
#[command(
    name = "magic monitors",
    about = "Arrange monitors (alias: mon). Without a command: a picker",
    after_help = "MONITOR is a connector (DP-3), `laptop`, or a part of the name (dell).\n\
Every arrangement is remembered for exactly the monitors that are connected. `mon install` \
brings it back when you plug them in, at login and after a config reload.\n\
Works on Hyprland (hyprctl) and on cospace, river and sway (wlr-randr).\n\
Exit: 0 ok, 1 error, 2 usage."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Sub>,
}

#[derive(Subcommand)]
enum Sub {
    /// Show the monitors
    #[command(visible_alias = "list")]
    Status {
        #[arg(long)]
        json: bool,
    },
    /// All on, side by side; SIDE is where the others stand, seen from the laptop
    Extend { side: Option<Side> },
    /// Only the laptop screen
    Laptop,
    /// Everything but the laptop screen
    External,
    /// Show the same on all (Hyprland)
    Mirror,
    /// Exactly these, from left to right
    Use {
        #[arg(required = true)]
        monitors: Vec<String>,
    },
    /// Turn one on
    On { monitor: String },
    /// Turn one off
    Off { monitor: String },
    /// Set the scale, such as 1.5
    Scale { monitor: String, scale: f64 },
    /// Set the mode, such as 2560x1440@144; without one, list them
    Mode {
        monitor: String,
        mode: Option<String>,
    },
    /// Remember the arrangement as it is now (after a change with another tool)
    Save,
    /// Forget the arrangement of the connected monitors
    Forget,
    /// Bring the remembered arrangement back
    Auto,
    /// Do `auto` whenever monitors come and go
    Watch,
    /// Run `watch` in the background from login on (systemd user unit)
    Install,
    /// Remove that again
    Uninstall,
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = Cli::parse_from(std::iter::once("magic monitors".to_string()).chain(args));
    match cli.cmd {
        Some(Sub::Install) => return common::install_watch("monitors", TARGET),
        Some(Sub::Uninstall) => return common::uninstall_watch("monitors"),
        _ => {}
    }
    let b = Backend::detect()?;
    let Some(cmd) = cli.cmd else {
        return if std::io::stdout().is_terminal() {
            pick(b)
        } else {
            status(b, false)
        };
    };
    if let Sub::Status { json } = cmd {
        return status(b, json);
    }
    if let Sub::Watch = cmd {
        return watch::run(b);
    }
    let ms = b.list()?;
    let mut mem = memory()?;
    let one = |q: &str| layout::find(&ms, q).unwrap_or_else(|e| usage_error("mon", &e));
    let want = match cmd {
        Sub::Extend { side } => extend(&ms, side, &mem)?,
        Sub::Laptop => laptop(&ms, &mem)?,
        Sub::External => external(&ms, &mem)?,
        Sub::Mirror => mirror(&ms, &mem)?,
        Sub::Use { monitors } => {
            let mut order: Vec<usize> = Vec::new();
            for i in monitors.iter().map(|q| one(q)) {
                if order.contains(&i) {
                    usage_error("mon", &format!("{} is named twice", ms[i].name));
                }
                order.push(i);
            }
            layout::use_only(&ms, &order, &mem)
        }
        Sub::On { monitor } => layout::switch(&ms, one(&monitor), true, &mem),
        Sub::Off { monitor } => layout::switch(&ms, one(&monitor), false, &mem),
        Sub::Scale { monitor, scale } => {
            if !(0.5..=4.0).contains(&scale) {
                usage_error("mon", "the scale goes from 0.5 to 4");
            }
            let i = on(&ms, one(&monitor))?;
            layout::change(&ms, i, |m| m.scale = scale)
        }
        Sub::Mode { monitor, mode } => {
            let i = one(&monitor);
            let Some(text) = mode else {
                for m in &ms[i].modes {
                    let now = ms[i].mode.is_some_and(|c| c.same(m));
                    println!("{} {m}", if now { "*" } else { " " });
                }
                return Ok(());
            };
            let i = on(&ms, i)?;
            let Some(mode) = Mode::parse(&text, &ms[i].modes) else {
                usage_error(
                    "mon",
                    &format!(
                        "{} has no mode {text}; `mon mode {}` lists them",
                        ms[i].name, ms[i].name
                    ),
                );
            };
            let want = layout::change(&ms, i, |m| m.mode = Some(mode));
            let got = arrange(b, &want)?;
            // A wrong mode can leave the monitor black, and nobody can type blind.
            if !keep() {
                arrange(b, &ms)?;
                println!(
                    "went back to {}",
                    ms[i].mode.map_or(String::new(), |m| m.to_string())
                );
                return Ok(());
            }
            return remember(&mut mem, &got);
        }
        Sub::Save => {
            remember(&mut mem, &ms)?;
            print_all(&ms);
            return Ok(());
        }
        Sub::Forget => {
            if mem.forget(&ms) {
                common::write_state(STATE, &mem)?;
                println!(
                    "forgotten; your desktop's own config decides from the next login or plug on"
                );
            } else {
                println!("nothing is remembered for these monitors");
            }
            return Ok(());
        }
        Sub::Auto => {
            match layout::automatic(&ms, &mem, watch::lid_closed()) {
                Some(want) => print_all(&arrange(b, &want)?),
                None if mem.knows(&ms) => println!("already as remembered"),
                None => println!("nothing is remembered for these monitors"),
            }
            return Ok(());
        }
        Sub::Status { .. } | Sub::Watch | Sub::Install | Sub::Uninstall => unreachable!(),
    };
    let got = arrange(b, &want)?;
    remember(&mut mem, &got)?;
    print_all(&got);
    Ok(())
}

fn memory() -> Result<Memory> {
    common::read_state(STATE)
}

fn remember(mem: &mut Memory, ms: &[Monitor]) -> Result<()> {
    mem.remember(ms);
    common::write_state(STATE, mem)
}

fn on(ms: &[Monitor], i: usize) -> Result<usize> {
    if !ms[i].on {
        bail!("{} is off (`mon on {}`)", ms[i].name, ms[i].name);
    }
    Ok(i)
}

fn need_two(ms: &[Monitor]) -> Result<()> {
    if ms.len() < 2 {
        bail!("only one monitor is connected");
    }
    Ok(())
}

fn extend(ms: &[Monitor], side: Option<Side>, mem: &Memory) -> Result<Vec<Monitor>> {
    need_two(ms)?;
    let side = side.or_else(|| layout::current_side(ms));
    Ok(layout::extend(ms, side.unwrap_or(Side::Right), mem))
}

fn panel(ms: &[Monitor]) -> Result<usize> {
    match ms.iter().position(|m| m.laptop) {
        Some(i) => Ok(i),
        None => bail!("this computer has no laptop screen"),
    }
}

fn laptop(ms: &[Monitor], mem: &Memory) -> Result<Vec<Monitor>> {
    Ok(layout::use_only(ms, &[panel(ms)?], mem))
}

fn external(ms: &[Monitor], mem: &Memory) -> Result<Vec<Monitor>> {
    let p = panel(ms)?;
    need_two(ms)?;
    let mut rest: Vec<usize> = (0..ms.len()).filter(|i| *i != p).collect();
    rest.sort_by_key(|&i| (!ms[i].on, ms[i].x));
    Ok(layout::use_only(ms, &rest, mem))
}

fn mirror(ms: &[Monitor], mem: &Memory) -> Result<Vec<Monitor>> {
    need_two(ms)?;
    Ok(layout::mirror(ms, mem))
}

/// The compositor needs a moment, and may not answer while it switches. Returns what it made of
/// `want`.
fn settle(b: Backend, want: &[Monitor]) -> Result<Vec<Monitor>> {
    let start = Instant::now();
    loop {
        let got = b.list();
        let past = |s| start.elapsed() > Duration::from_secs(s);
        match got {
            Ok(got) if layout::matches(want, &got) || past(2) => return Ok(got),
            Err(e) if past(6) => return Err(e),
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Changes the monitors and checks that it happened. Never leaves all of them off.
fn arrange(b: Backend, want: &[Monitor]) -> Result<Vec<Monitor>> {
    if !want.iter().any(|m| m.on && m.mirror.is_none()) {
        bail!("that would turn off the last monitor");
    }
    b.apply(want)?;
    let mut got = settle(b, want)?;
    if let Some(better) = layout::adjust(want, &got) {
        for (w, n) in want.iter().zip(&better) {
            if (w.scale - n.scale).abs() >= 0.01 {
                eprintln!(
                    "mon: {} cannot use scale {}, it is {}",
                    w.name, w.scale, n.scale
                );
            }
        }
        b.apply(&better)?;
        got = settle(b, &better)?;
    }
    for w in want {
        let Some(g) = got.iter().find(|g| g.name == w.name) else {
            bail!("{} was unplugged meanwhile", w.name);
        };
        if g.on != w.on {
            bail!(
                "{} did not turn {}",
                w.name,
                if w.on { "on" } else { "off" }
            );
        }
    }
    Ok(got)
}

/// Asks to keep a mode; no answer within 10 seconds is a no. Scripts are not asked.
fn keep() -> bool {
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        return true;
    }
    print!("Enter keeps this mode; it goes back in 10 seconds ");
    let _ = std::io::stdout().flush();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut l = String::new();
        let _ = tx.send(std::io::stdin().read_line(&mut l).is_ok_and(|n| n > 0));
    });
    let yes = rx.recv_timeout(Duration::from_secs(10)).unwrap_or(false);
    if !yes {
        println!();
    }
    yes
}

fn describe(m: &Monitor) -> String {
    if !m.on {
        return "off".into();
    }
    if let Some(o) = &m.mirror {
        return format!("mirrors {o}");
    }
    let mode = m.mode.map_or("?".into(), |m| m.to_string());
    let scale = (m.scale * 100.0).round() / 100.0;
    format!("{mode}  scale {scale}  at {},{}", m.x, m.y)
}

fn lines(ms: &[Monitor]) -> Vec<String> {
    let mut v: Vec<&Monitor> = ms.iter().collect();
    v.sort_by_key(|m| (!m.on, m.x, m.y));
    let wide = |f: fn(&Monitor) -> &str| v.iter().map(|m| f(m).chars().count()).max();
    let l = wide(|m| &m.label).unwrap_or(0);
    let n = wide(|m| &m.name).unwrap_or(0);
    v.iter()
        .map(|m| format!("{:<l$}  {:<n$}  {}", m.label, m.name, describe(m)))
        .collect()
}

fn print_all(ms: &[Monitor]) {
    for l in lines(ms) {
        println!("{l}");
    }
}

fn status(b: Backend, json: bool) -> Result<()> {
    let ms = b.list()?;
    let remembered = memory()?.knows(&ms);
    if json {
        let v = serde_json::json!({ "remembered": remembered, "monitors": ms });
        println!("{v}");
        return Ok(());
    }
    print_all(&ms);
    if remembered {
        println!("remembered for these monitors");
    }
    Ok(())
}

type Make = fn(&[Monitor], &Memory) -> Result<Vec<Monitor>>;

/// What the picker offers for these monitors.
fn choices(ms: &[Monitor], can_mirror: bool) -> Vec<(&'static str, Make)> {
    let mut v: Vec<(&'static str, Make)> = Vec::new();
    if ms.len() < 2 {
        return v;
    }
    let has_panel = ms.iter().any(|m| m.laptop);
    if has_panel {
        v.extend([
            (
                "Monitor left of the laptop",
                (|m, k| extend(m, Some(Side::Left), k)) as Make,
            ),
            ("Monitor right of the laptop", |m, k| {
                extend(m, Some(Side::Right), k)
            }),
            ("Monitor above the laptop", |m, k| {
                extend(m, Some(Side::Above), k)
            }),
            ("Only the monitor", external),
            ("Only the laptop", laptop),
        ]);
    } else {
        v.push(("All, side by side", |m, k| extend(m, None, k)));
    }
    if can_mirror {
        v.push(("The same on all", mirror));
    }
    v
}

fn pick(b: Backend) -> Result<()> {
    let ms = b.list()?;
    let list = choices(&ms, b == Backend::Hyprland);
    if list.is_empty() {
        return status(b, false);
    }
    let Some(i) = pick_row(&ms, &list)? else {
        return Ok(());
    };
    let mut mem = memory()?;
    let got = arrange(b, &list[i].1(&ms, &mem)?)?;
    remember(&mut mem, &got)?;
    print_all(&got);
    Ok(())
}

fn pick_row(ms: &[Monitor], list: &[(&str, Make)]) -> Result<Option<usize>> {
    let mem = Memory::default();
    let same = |want: &[Monitor]| {
        want.iter().zip(ms).all(|(w, m)| {
            w.on == m.on && w.mirror == m.mirror && (!w.on || (w.x, w.y) == (m.x, m.y))
        })
    };
    let now = list
        .iter()
        .position(|(_, f)| f(ms, &mem).is_ok_and(|w| same(&w)));
    let mut sel = now.unwrap_or(0);
    let mut tty = Tty::open()?;
    loop {
        let mut rows: Vec<Line> = lines(ms)
            .into_iter()
            .map(|l| Line::from(Span::styled(format!("  {l}"), tty.pal.muted)))
            .collect();
        rows.push(Line::default());
        rows.extend(list.iter().enumerate().map(|(i, (text, _))| {
            let mark = if now == Some(i) { "●" } else { " " };
            tui::row_line(&tty.pal, &format!("{} {mark} {text}", i + 1), "", i == sel)
        }));
        tty.draw(&Screen {
            header: Line::from(Span::styled("  monitors", tty.pal.bold)),
            rows,
            footer: format!("  ↑↓/1-{} pick  enter set  q quit", list.len()),
            cursor: None,
        })?;
        let Some(k) = tui::read_key()? else { continue };
        if tui::is_ctrl(&k, 'c') {
            return Ok(None);
        }
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => sel = sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => sel = (sel + 1).min(list.len() - 1),
            KeyCode::Enter => return Ok(Some(sel)),
            KeyCode::Esc | KeyCode::Char('q') => return Ok(None),
            KeyCode::Char(c) => {
                if let Some(d) = c.to_digit(10).map(|d| d as usize)
                    && (1..=list.len()).contains(&d)
                {
                    return Ok(Some(d - 1));
                }
            }
            _ => {}
        }
    }
}
