//! `magic apps` (`ap`): live resource monitor grouped by application.
//!
//! Grouping lives in `apps/group.rs` (pure, tested), sampling in
//! `apps/sample.rs`. `ap --once` prints a table; otherwise a TUI on /dev/tty
//! refreshes every second.

mod group;
mod sample;

use std::collections::{HashMap, VecDeque};
use std::io::IsTerminal;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::text::{Line, Span};

use crate::tui::{self, Palette, Screen, Tty};
use group::{App, Proc, Sort};
use sample::Sampler;

const USAGE: &str = "usage: ap [--once] [--sort cpu|mem|io]\n  keys: ↑↓ move  enter expand  c/m/i sort  / filter  k kill  q quit";
const TICK: Duration = Duration::from_secs(1);
const HIST: usize = 60;

fn parse_sort(s: &str) -> Option<Sort> {
    match s {
        "c" | "cpu" => Some(Sort::Cpu),
        "m" | "mem" | "memory" => Some(Sort::Mem),
        "i" | "io" | "disk" => Some(Sort::Io),
        _ => None,
    }
}

pub fn run(args: Vec<String>) -> Result<()> {
    let mut once = false;
    let mut sort = Sort::Cpu;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--once" | "-1" => once = true,
            "--sort" | "-s" => {
                let v = it.next().map(String::as_str).unwrap_or("");
                sort = parse_sort(v).ok_or_else(|| anyhow::anyhow!("bad sort `{v}`\n{USAGE}"))?;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ => bail!("unknown argument `{a}`\n{USAGE}"),
        }
    }
    let mut s = Sampler::new()?;
    if once || !std::io::stdout().is_terminal() {
        std::thread::sleep(TICK);
        let procs = s.sample();
        let mut apps = group::aggregate(&procs, &group::assign(&procs, &s.desk));
        group::sort(&mut apps, sort);
        print!("{}", table(&apps));
        return Ok(());
    }
    live(s, sort)
}

/// `1.5G`, `340M`, `12K`, `512B`.
pub fn human(b: u64) -> String {
    const U: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b}B")
    } else if v < 10.0 {
        format!("{v:.1}{}", U[i])
    } else {
        format!("{v:.0}{}", U[i])
    }
}

/// Sparkline of `vals` (last `w` points) scaled to `max`.
pub fn spark(vals: &VecDeque<f32>, w: usize, max: f32) -> String {
    const B: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let skip = vals.len().saturating_sub(w);
    let s: String = vals
        .iter()
        .skip(skip)
        .map(|v| {
            let f = if max > 0.0 {
                (v / max).clamp(0.0, 1.0)
            } else {
                0.0
            };
            B[(f * 7.0).round() as usize]
        })
        .collect();
    format!("{s:>w$}")
}

/// Horizontal bar: `frac` of `w` cells.
pub fn bar(frac: f32, w: usize) -> String {
    let n = ((frac.clamp(0.0, 1.0) * w as f32).round() as usize).min(w);
    format!("{}{}", "█".repeat(n), "·".repeat(w - n))
}

fn trunc(s: &str, w: usize) -> String {
    if s.chars().count() <= w {
        format!("{s:<w$}")
    } else {
        let t: String = s.chars().take(w.saturating_sub(1)).collect();
        format!("{t}…")
    }
}

/// Plain table for `--once`.
pub fn table(apps: &[App]) -> String {
    let w = apps
        .iter()
        .map(|a| a.name.chars().count())
        .max()
        .unwrap_or(3)
        .clamp(3, 32);
    let mut s = format!(
        "{:<w$}  {:>6}  {:>6}  {:>5}  {:>7}\n",
        "APP", "CPU%", "MEM", "PROCS", "IO/s"
    );
    for a in apps {
        s += &format!(
            "{}  {:>6.1}  {:>6}  {:>5}  {:>7}\n",
            trunc(&a.name, w),
            a.cpu,
            human(a.rss),
            a.pids.len(),
            human(a.io)
        );
    }
    s
}

fn matches(a: &App, q: &str) -> bool {
    q.is_empty() || {
        let q = q.to_lowercase();
        a.name.to_lowercase().contains(&q) || a.key.to_lowercase().contains(&q)
    }
}

/// Interactive state, independent of the terminal.
struct View {
    sort: Sort,
    filter: String,
    filtering: bool,
    sel: usize,
    scroll: usize,
    expanded: Option<String>,
    confirm: Option<String>,
    msg: String,
    hist: HashMap<String, VecDeque<f32>>,
    apps: Vec<App>,
    procs: HashMap<u32, Proc>,
    pss: HashMap<u32, u64>,
}

enum Act {
    None,
    Quit,
    Kill(Vec<u32>, String),
}

impl View {
    fn new(sort: Sort) -> Self {
        Self {
            sort,
            filter: String::new(),
            filtering: false,
            sel: 0,
            scroll: 0,
            expanded: None,
            confirm: None,
            msg: String::new(),
            hist: HashMap::new(),
            apps: Vec::new(),
            procs: HashMap::new(),
            pss: HashMap::new(),
        }
    }

    fn visible(&self) -> Vec<&App> {
        self.apps
            .iter()
            .filter(|a| matches(a, &self.filter))
            .collect()
    }

    fn selected_key(&self) -> Option<String> {
        self.visible().get(self.sel).map(|a| a.key.clone())
    }

    /// Feed a new sample; keeps the selection on the same app.
    fn update(&mut self, procs: Vec<Proc>, apps: Vec<App>) {
        let keep = self.selected_key();
        for a in &apps {
            let h = self.hist.entry(a.key.clone()).or_default();
            if h.len() == HIST {
                h.pop_front();
            }
            h.push_back(a.cpu);
        }
        self.hist.retain(|k, _| apps.iter().any(|a| &a.key == k));
        self.apps = apps;
        group::sort(&mut self.apps, self.sort);
        self.procs = procs.into_iter().map(|p| (p.pid, p)).collect();
        if let Some(k) = keep
            && let Some(i) = self.visible().iter().position(|a| a.key == k)
        {
            self.sel = i;
        }
        self.clamp();
    }

    fn clamp(&mut self) {
        let n = self.visible().len();
        self.sel = self.sel.min(n.saturating_sub(1));
    }

    fn key(&mut self, code: KeyCode) -> Act {
        if let Some(k) = self.confirm.take() {
            if matches!(code, KeyCode::Char('y' | 'Y')) {
                if let Some(a) = self.apps.iter().find(|a| a.key == k) {
                    return Act::Kill(a.pids.clone(), a.name.clone());
                }
            } else {
                self.msg = "kill cancelled".into();
            }
            return Act::None;
        }
        if self.filtering {
            match code {
                KeyCode::Enter | KeyCode::Esc => self.filtering = false,
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Char(c) => self.filter.push(c),
                _ => {}
            }
            self.sel = 0;
            self.scroll = 0;
            return Act::None;
        }
        let n = self.visible().len();
        match code {
            KeyCode::Char('q') => return Act::Quit,
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.clamp();
            }
            KeyCode::Esc => return Act::Quit,
            KeyCode::Up => self.sel = self.sel.saturating_sub(1),
            KeyCode::Down if self.sel + 1 < n => self.sel += 1,
            KeyCode::PageUp => self.sel = self.sel.saturating_sub(10),
            KeyCode::PageDown => self.sel = (self.sel + 10).min(n.saturating_sub(1)),
            KeyCode::Home => self.sel = 0,
            KeyCode::End => self.sel = n.saturating_sub(1),
            KeyCode::Enter | KeyCode::Right | KeyCode::Left => {
                let k = self.selected_key();
                self.expanded = if self.expanded == k { None } else { k };
            }
            KeyCode::Char(c @ ('c' | 'm' | 'i')) => {
                let keep = self.selected_key();
                self.sort = parse_sort(&c.to_string()).unwrap_or(Sort::Cpu);
                group::sort(&mut self.apps, self.sort);
                if let Some(k) = keep {
                    self.sel = self.visible().iter().position(|a| a.key == k).unwrap_or(0);
                }
            }
            KeyCode::Char('/') => {
                self.filtering = true;
                self.filter.clear();
            }
            KeyCode::Char('k') => {
                if let Some((key, name, n)) = self
                    .visible()
                    .get(self.sel)
                    .map(|a| (a.key.clone(), a.name.clone(), a.pids.len()))
                {
                    self.msg = format!("kill {name} ({n} procs)? y/n");
                    self.confirm = Some(key);
                }
            }
            _ => {}
        }
        Act::None
    }

    fn screen(&mut self, pal: &Palette, width: u16, height: u16, s: &Sampler) -> Screen {
        let vis: Vec<App> = self.visible().into_iter().cloned().collect();
        let total_cpu: f32 = self.apps.iter().map(|a| a.cpu).sum();
        let total_rss: u64 = self.apps.iter().map(|a| a.rss).sum();
        let nproc: usize = self.apps.iter().map(|a| a.pids.len()).sum();
        let filt = if self.filtering || !self.filter.is_empty() {
            format!("  /{}", self.filter)
        } else {
            String::new()
        };
        let header = Line::from(vec![
            Span::styled("  apps".to_string(), pal.bold),
            Span::styled(
                format!(
                    "  {} apps · {nproc} procs · cpu {:.0}%/{} · mem {}/{} · sort {}{filt}",
                    self.apps.len(),
                    total_cpu,
                    s.ncpu * 100,
                    human(total_rss),
                    human(s.total_mem),
                    self.sort.label(),
                ),
                pal.muted,
            ),
        ]);

        let w = width as usize;
        let name_w = 22.min(w.saturating_sub(40)).max(8);
        let fixed = 2 + name_w + 7 + 11 + 7 + 6 + 8 + 2;
        let spark_w = w.saturating_sub(fixed).min(HIST);
        let core_max = 100.0f32;

        let mut rows = vec![Line::from(Span::styled(
            format!(
                "  {:<name_w$} {:>6} {:<10} {:>6} {:>5} {:>7}  {}",
                "APP",
                "CPU%",
                "",
                "MEM",
                "PROCS",
                "IO/s",
                if spark_w > 0 { "CPU 60s" } else { "" }
            ),
            pal.muted,
        ))];
        // (row index of the selected app, body rows)
        let mut body: Vec<Line<'static>> = Vec::new();
        let mut sel_row = 0;
        for (i, a) in vis.iter().enumerate() {
            if i == self.sel {
                sel_row = body.len();
            }
            let name = trunc(&a.name, name_w);
            let name = if i == self.sel {
                Span::styled(name, pal.sel)
            } else {
                Span::raw(name)
            };
            let empty = VecDeque::new();
            let h = self.hist.get(&a.key).unwrap_or(&empty);
            let spark_max = h.iter().copied().fold(core_max, f32::max);
            body.push(Line::from(vec![
                Span::raw("  "),
                name,
                Span::raw(format!(" {:>6.1} ", a.cpu)),
                Span::styled(
                    bar(a.cpu / (s.ncpu as f32 * 100.0).max(1.0) * 4.0, 10),
                    pal.ok,
                ),
                Span::raw(format!(" {:>6}", human(a.rss))),
                Span::styled(format!(" {:>5}", a.pids.len()), pal.muted),
                Span::raw(format!(" {:>7}  ", human(a.io))),
                Span::styled(spark(h, spark_w, spark_max), pal.ok),
            ]));
            if self.expanded.as_deref() == Some(a.key.as_str()) {
                let mut ps: Vec<&Proc> = a.pids.iter().filter_map(|p| self.procs.get(p)).collect();
                ps.sort_by(|x, y| y.cpu.total_cmp(&x.cpu).then(y.rss.cmp(&x.rss)));
                for p in ps {
                    let pss = self
                        .pss
                        .entry(p.pid)
                        .or_insert_with(|| sample::pss(p.pid).unwrap_or(0));
                    let pss = if *pss > 0 {
                        format!(" pss {}", human(*pss))
                    } else {
                        String::new()
                    };
                    body.push(Line::from(Span::styled(
                        format!(
                            "    {:>7} {:<w2$} {:>6.1}            {:>6}       {:>7}  {pss}",
                            p.pid,
                            trunc(&p.name, name_w.saturating_sub(6)),
                            p.cpu,
                            human(p.rss),
                            human(p.io),
                            w2 = name_w.saturating_sub(6),
                        ),
                        pal.muted,
                    )));
                }
            }
        }
        let h = tui::body_height(height).saturating_sub(1);
        if sel_row < self.scroll {
            self.scroll = sel_row;
        } else if h > 0 && sel_row >= self.scroll + h {
            self.scroll = sel_row + 1 - h;
        }
        rows.extend(body.into_iter().skip(self.scroll).take(h));
        let footer = if !self.msg.is_empty() {
            format!("  {}", self.msg)
        } else if self.filtering {
            "  type to filter  enter/esc done".into()
        } else {
            "  ↑↓ move  enter expand  c/m/i sort  / filter  k kill  q quit".into()
        };
        Screen {
            header,
            rows,
            footer,
            cursor: None,
        }
    }
}

fn live(mut s: Sampler, sort: Sort) -> Result<()> {
    let mut v = View::new(sort);
    let mut tty = Tty::open()?;
    let mut next = Instant::now();
    // pids that got SIGTERM: escalate to SIGKILL after the deadline.
    let mut pending: Vec<(Vec<u32>, String, Instant)> = Vec::new();
    loop {
        if Instant::now() >= next {
            let procs = s.sample();
            let apps = group::aggregate(&procs, &group::assign(&procs, &s.desk));
            v.pss.clear();
            v.update(procs, apps);
            pending.retain(|(pids, name, at)| {
                if Instant::now() < *at {
                    return true;
                }
                let left = s.signal(pids, true);
                if left > 0 {
                    v.msg = format!("{name}: SIGKILL sent to {left}");
                }
                false
            });
            next = Instant::now() + TICK;
        }
        let (w, h) = tty.size()?;
        tty.draw(&v.screen(&tty.pal, w, h, &s))?;
        if !event::poll(next.saturating_duration_since(Instant::now()))? {
            continue;
        }
        let Event::Key(k) = event::read()? else {
            continue;
        };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        if tui::is_ctrl(&k, 'c') {
            return Ok(());
        }
        if v.confirm.is_none() {
            v.msg.clear();
        }
        match v.key(k.code) {
            Act::None => {}
            Act::Quit => return Ok(()),
            Act::Kill(pids, name) => {
                let n = s.signal(&pids, false);
                v.msg = format!("{name}: SIGTERM sent to {n}");
                pending.push((pids, name, Instant::now() + Duration::from_secs(3)));
                next = Instant::now();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(key: &str, cpu: f32, rss: u64) -> App {
        App {
            key: key.into(),
            name: key.trim_start_matches("exe:").into(),
            pids: vec![1, 2],
            cpu,
            rss,
            io: 0,
        }
    }

    #[test]
    fn human_units() {
        assert_eq!(human(512), "512B");
        assert_eq!(human(1536), "1.5K");
        assert_eq!(human(340 * 1024 * 1024), "340M");
        assert_eq!(human(3 * 1024 * 1024 * 1024 / 2), "1.5G");
    }

    #[test]
    fn spark_and_bar_shapes() {
        let v: VecDeque<f32> = [0.0, 50.0, 100.0].into_iter().collect();
        assert_eq!(spark(&v, 3, 100.0), "▁▅█");
        assert_eq!(spark(&v, 5, 100.0), "  ▁▅█");
        assert_eq!(spark(&v, 2, 100.0), "▅█");
        assert_eq!(bar(0.5, 4), "██··");
        assert_eq!(bar(2.0, 4), "████");
    }

    #[test]
    fn table_lists_apps() {
        let t = table(&[app("exe:firefox", 12.5, 2048)]);
        let mut l = t.lines();
        assert!(l.next().unwrap().starts_with("APP"));
        let row = l.next().unwrap();
        assert!(row.starts_with("firefox") && row.contains("12.5") && row.contains("2.0K"));
    }

    #[test]
    fn view_sort_filter_expand_kill() {
        let mut v = View::new(Sort::Cpu);
        v.update(
            vec![],
            vec![
                app("exe:a", 1.0, 900),
                app("exe:b", 5.0, 100),
                app("exe:c", 3.0, 500),
            ],
        );
        assert_eq!(v.selected_key().as_deref(), Some("exe:b"));
        v.key(KeyCode::Down);
        assert_eq!(v.selected_key().as_deref(), Some("exe:c"));
        v.key(KeyCode::Char('m'));
        assert_eq!(v.apps[0].key, "exe:a");
        assert_eq!(v.selected_key().as_deref(), Some("exe:c"));
        v.key(KeyCode::Enter);
        assert_eq!(v.expanded.as_deref(), Some("exe:c"));
        v.key(KeyCode::Char('/'));
        v.key(KeyCode::Char('b'));
        v.key(KeyCode::Enter);
        assert_eq!(v.visible().len(), 1);
        assert!(matches!(v.key(KeyCode::Char('k')), Act::None));
        assert!(v.confirm.is_some());
        assert!(matches!(v.key(KeyCode::Char('n')), Act::None));
        v.key(KeyCode::Char('k'));
        match v.key(KeyCode::Char('y')) {
            Act::Kill(p, n) => assert_eq!((p, n.as_str()), (vec![1, 2], "b")),
            _ => panic!("expected kill"),
        }
        v.key(KeyCode::Esc);
        assert_eq!(v.visible().len(), 3);
        assert!(matches!(v.key(KeyCode::Char('q')), Act::Quit));
    }
}
