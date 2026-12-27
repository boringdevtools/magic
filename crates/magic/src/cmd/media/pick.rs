//! `magic media` without a job: choose files, a job and its value from lists. The result is a
//! command line, so that the list teaches the command.

use std::path::Path;

use anyhow::{Result, bail};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::{Line, Span};

use super::args::{self, Kind};
use crate::tui::{self, ListNav, Screen, Tty};

struct Item {
    /// The name of the job on the command line.
    job: &'static str,
    title: &'static str,
    kinds: &'static [Kind],
    /// What to ask for, with something to choose from; an empty value means "without".
    ask: Option<(&'static str, &'static [(&'static str, &'static str)])>,
    valid: fn(&str) -> bool,
}

const ALL: &[Kind] = &[Kind::Image, Kind::Gif, Kind::Video];
const VIDEO: &[Kind] = &[Kind::Video];
const PICTURE: &[Kind] = &[Kind::Image, Kind::Gif];

fn none(_: &str) -> bool {
    false
}

fn times(t: &str) -> bool {
    let v: Vec<Option<f64>> = t.split_whitespace().map(args::time).collect();
    match v[..] {
        [Some(_)] => true,
        [Some(a), Some(b)] => a < b,
        _ => false,
    }
}

const JOBS: &[Item] = &[
    Item {
        job: "small",
        title: "Make smaller",
        kinds: &[Kind::Image, Kind::Video],
        ask: Some((
            "largest size, such as 8mb",
            &[
                ("", "as small as it still looks good"),
                ("500kb", ""),
                ("1mb", ""),
                ("10mb", ""),
                ("25mb", ""),
                ("50mb", ""),
            ],
        )),
        valid: |t| args::size(t).is_some(),
    },
    Item {
        job: "resize",
        title: "Resize",
        kinds: PICTURE,
        ask: Some((
            "size, such as 1600 (longest side), 1600x900 or 50%",
            &[
                ("50%", ""),
                ("2560", ""),
                ("1920", ""),
                ("1280", ""),
                ("800", ""),
            ],
        )),
        valid: |t| args::geometry(t).is_some(),
    },
    Item {
        job: "convert",
        title: "Convert to JPG, PNG, WebP or AVIF",
        kinds: &[Kind::Image],
        ask: Some((
            "format",
            &[("jpg", ""), ("png", ""), ("webp", ""), ("avif", "")],
        )),
        valid: none,
    },
    Item {
        job: "convert",
        title: "Convert to MP4 or a still picture",
        kinds: &[Kind::Gif],
        ask: Some(("format", &[("mp4", ""), ("png", ""), ("jpg", "")])),
        valid: none,
    },
    Item {
        job: "convert",
        title: "Convert to MP4",
        kinds: VIDEO,
        ask: Some(("format", &[("mp4", "plays everywhere")])),
        valid: none,
    },
    Item {
        job: "trim",
        title: "Trim",
        kinds: VIDEO,
        ask: Some(("from and to, such as 0:05 0:20", &[])),
        valid: times,
    },
    Item {
        job: "gif",
        title: "Make a GIF",
        kinds: VIDEO,
        ask: Some(("from and to, such as 0:05 0:20", &[("", "the whole video")])),
        valid: times,
    },
    Item {
        job: "sound",
        title: "Save the sound",
        kinds: VIDEO,
        ask: Some(("format", &[("mp3", ""), ("m4a", ""), ("wav", "")])),
        valid: none,
    },
    Item {
        job: "mute",
        title: "Remove the sound",
        kinds: VIDEO,
        ask: None,
        valid: none,
    },
    Item {
        job: "strip",
        title: "Remove the place and other hidden details",
        kinds: ALL,
        ask: None,
        valid: none,
    },
];

enum Stage {
    Files,
    Jobs,
    Value(&'static Item),
}

enum Flow {
    Stay,
    Quit,
    Run(Vec<String>),
}

struct Entry {
    name: String,
    size: u64,
    marked: bool,
}

struct Picker {
    files: Vec<Entry>,
    /// Named on the command line: there is no list of files to go back to.
    given: bool,
    stage: Stage,
    nav: ListNav,
    note: String,
}

/// One line of a list: what it stands for, its text and a remark.
struct Row {
    at: usize,
    text: String,
    more: String,
}

impl Picker {
    fn new(files: Vec<Entry>, given: bool) -> Picker {
        Picker {
            files,
            given,
            stage: if given { Stage::Jobs } else { Stage::Files },
            nav: ListNav::default(),
            note: String::new(),
        }
    }

    fn go(&mut self, stage: Stage) {
        self.stage = stage;
        self.nav = ListNav::default();
        self.note.clear();
    }

    fn chosen(&self) -> Vec<&str> {
        let v = self.files.iter().filter(|f| f.marked);
        v.map(|f| f.name.as_str()).collect()
    }

    fn rows(&self) -> Vec<Row> {
        let q = self.nav.query.to_lowercase();
        let hit = |t: &str| t.to_lowercase().contains(&q);
        match &self.stage {
            Stage::Files => {
                let all = self.files.iter().enumerate();
                all.filter(|(_, f)| hit(&f.name))
                    .map(|(at, f)| Row {
                        at,
                        text: format!("{} {}", if f.marked { "●" } else { " " }, f.name),
                        more: format!("  {}", args::human(f.size)),
                    })
                    .collect()
            }
            Stage::Jobs => {
                let kinds: Vec<Option<Kind>> = self
                    .chosen()
                    .iter()
                    .map(|f| Kind::of(Path::new(f)))
                    .collect();
                let fits = |i: &Item| {
                    kinds
                        .iter()
                        .all(|k| k.is_some_and(|k| i.kinds.contains(&k)))
                };
                let all = JOBS.iter().enumerate();
                all.filter(|(_, i)| fits(i) && (hit(i.title) || hit(i.job)))
                    .map(|(at, i)| Row {
                        at,
                        text: i.title.into(),
                        more: format!("  {}", i.job),
                    })
                    .collect()
            }
            Stage::Value(i) => {
                let values = i.ask.map_or(&[][..], |a| a.1);
                let all = values.iter().enumerate();
                all.filter(|(_, (v, what))| hit(v) || hit(what))
                    .map(|(at, (v, what))| Row {
                        at,
                        text: if v.is_empty() { *what } else { *v }.into(),
                        more: if v.is_empty() || what.is_empty() {
                            String::new()
                        } else {
                            format!("  {what}")
                        },
                    })
                    .collect()
            }
        }
    }

    fn command(&self, item: &Item, value: &str) -> Vec<String> {
        let mut v = vec![item.job.to_string()];
        let safe = |f: &str| {
            if f.starts_with('-') {
                format!("./{f}")
            } else {
                f.to_string()
            }
        };
        v.extend(self.chosen().into_iter().map(safe));
        v.extend(value.split_whitespace().map(String::from));
        v
    }

    fn key(&mut self, k: &KeyEvent) -> Flow {
        if tui::is_ctrl(k, 'c') {
            return Flow::Quit;
        }
        let rows = self.rows();
        let row = rows.get(self.nav.selection).map(|r| r.at);
        match (k.code, &self.stage) {
            (KeyCode::Esc, Stage::Files) => return Flow::Quit,
            (KeyCode::Esc, Stage::Jobs) if self.given => return Flow::Quit,
            (KeyCode::Esc, Stage::Jobs) => self.go(Stage::Files),
            (KeyCode::Esc, Stage::Value(_)) => self.go(Stage::Jobs),
            (KeyCode::Tab, Stage::Files) | (KeyCode::Char(' '), Stage::Files) => {
                if let Some(at) = row {
                    self.files[at].marked = !self.files[at].marked;
                    self.nav.selection = (self.nav.selection + 1).min(rows.len() - 1);
                }
            }
            (KeyCode::Enter, Stage::Files) => {
                if self.chosen().is_empty() {
                    let Some(at) = row else { return Flow::Stay };
                    self.files[at].marked = true;
                }
                self.go(Stage::Jobs);
                if self.rows().is_empty() {
                    self.note = "no job fits all of these files".into();
                }
            }
            (KeyCode::Enter, Stage::Jobs) => {
                if let Some(at) = row {
                    let item = &JOBS[at];
                    if item.ask.is_none() {
                        return Flow::Run(self.command(item, ""));
                    }
                    self.go(Stage::Value(item));
                }
            }
            (KeyCode::Enter, Stage::Value(item)) => {
                let item = *item;
                let typed = self.nav.query.trim();
                if (item.valid)(typed) {
                    return Flow::Run(self.command(item, typed));
                }
                match (row, item.ask) {
                    (Some(at), Some((_, values))) => {
                        return Flow::Run(self.command(item, values[at].0));
                    }
                    (_, Some((what, _))) => self.note = format!("type the {what}"),
                    _ => {}
                }
            }
            _ => {
                self.nav.handle(k, rows.len());
                self.note.clear();
            }
        }
        Flow::Stay
    }

    fn screen(&mut self, pal: &tui::Palette, height: u16) -> Screen {
        let rows = self.rows();
        // Two lines for the title.
        let room = tui::body_height(height).saturating_sub(2);
        self.nav.clamp_selection(rows.len());
        self.nav.adjust_scroll(room);
        let marked = self.chosen();
        let what = match marked[..] {
            [f] => f.to_string(),
            _ => format!("{} files", marked.len()),
        };
        let (title, keys) = match &self.stage {
            Stage::Files if marked.is_empty() => (
                "Pictures and videos here".to_string(),
                "enter choose  space mark several  esc quit",
            ),
            Stage::Files => (
                format!("{} marked", marked.len()),
                "enter go on  space mark  esc quit",
            ),
            Stage::Jobs if self.given => (what, "enter choose  esc quit"),
            Stage::Jobs => (what, "enter choose  esc back"),
            Stage::Value(i) => {
                let ask = i.ask.map_or("", |a| a.0);
                (
                    format!("{}: {what}  ({ask})", i.title),
                    "enter start  esc back",
                )
            }
        };
        let title = if self.note.is_empty() {
            title
        } else {
            self.note.clone()
        };
        let mut lines = vec![
            Line::from(Span::styled(format!("  {title}"), pal.muted)),
            Line::default(),
        ];
        let from = self.nav.scroll_offset;
        for (n, r) in rows.iter().enumerate().skip(from).take(room) {
            lines.push(tui::row_line(
                pal,
                &r.text,
                &r.more,
                n == self.nav.selection,
            ));
        }
        Screen {
            header: self.nav.header(pal),
            rows: lines,
            footer: format!("  ↑↓ {keys}  type to filter"),
            cursor: Some(self.nav.cursor_col()),
        }
    }
}

/// The pictures and videos of the current folder, newest first.
fn here() -> Result<Vec<Entry>> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(".")?.flatten() {
        // Names that are not UTF-8 cannot be given on this command line.
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || Kind::of(Path::new(&name)).is_none() {
            continue;
        }
        if let Ok(m) = std::fs::metadata(&name)
            && m.is_file()
        {
            v.push((m.modified().ok(), name, m.len()));
        }
    }
    v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let entry = |(_, name, size)| Entry {
        name,
        size,
        marked: false,
    };
    Ok(v.into_iter().map(entry).collect())
}

/// The arguments of the chosen command; `None` when the user left.
pub fn pick(given: Vec<String>) -> Result<Option<Vec<String>>> {
    let named = !given.is_empty();
    let files = if named {
        let entry = |name| Entry {
            name,
            size: 0,
            marked: true,
        };
        given.into_iter().map(entry).collect()
    } else {
        here()?
    };
    if files.is_empty() {
        bail!("no pictures or videos in this folder");
    }
    let mut p = Picker::new(files, named);
    if named && p.rows().is_empty() {
        bail!("no job fits all of these files");
    }
    let mut tty = Tty::open()?;
    loop {
        let screen = p.screen(&tty.pal, tty.size()?.1);
        tty.draw(&screen)?;
        let Some(k) = tui::read_key()? else { continue };
        match p.key(&k) {
            Flow::Stay => {}
            Flow::Quit => return Ok(None),
            Flow::Run(v) => return Ok(Some(v)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;

    fn picker(names: &[&str]) -> Picker {
        let entry = |n: &&str| Entry {
            name: n.to_string(),
            size: 1000,
            marked: false,
        };
        Picker::new(names.iter().map(entry).collect(), false)
    }

    fn press(p: &mut Picker, code: KeyCode) -> Flow {
        p.key(&KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn write(p: &mut Picker, text: &str) {
        for c in text.chars() {
            press(p, KeyCode::Char(c));
        }
    }

    fn ran(f: Flow) -> String {
        match f {
            Flow::Run(v) => v.join(" "),
            Flow::Stay => "stay".into(),
            Flow::Quit => "quit".into(),
        }
    }

    fn jobs(p: &Picker) -> Vec<String> {
        p.rows().iter().map(|r| r.more.trim().to_string()).collect()
    }

    #[test]
    fn a_video_to_a_typed_size() {
        let mut p = picker(&["a.jpg", "demo.mp4"]);
        write(&mut p, "demo");
        press(&mut p, KeyCode::Enter);
        assert_eq!(
            jobs(&p),
            ["small", "convert", "trim", "gif", "sound", "mute", "strip"]
        );
        press(&mut p, KeyCode::Enter);
        write(&mut p, "8mb");
        assert_eq!(ran(press(&mut p, KeyCode::Enter)), "small demo.mp4 8mb");
    }

    #[test]
    fn several_files_only_get_common_jobs() {
        let mut p = picker(&["a.jpg", "-b.png", "demo.mp4"]);
        press(&mut p, KeyCode::Char(' '));
        press(&mut p, KeyCode::Char(' '));
        press(&mut p, KeyCode::Enter);
        assert_eq!(jobs(&p), ["small", "resize", "convert", "strip"]);
        write(&mut p, "resi");
        press(&mut p, KeyCode::Enter);
        press(&mut p, KeyCode::Down);
        let done = ran(press(&mut p, KeyCode::Enter));
        assert_eq!(done, "resize a.jpg ./-b.png 2560");
    }

    #[test]
    fn trim_waits_for_valid_times() {
        let mut p = picker(&["demo.mp4"]);
        press(&mut p, KeyCode::Enter);
        write(&mut p, "trim");
        press(&mut p, KeyCode::Enter);
        assert_eq!(ran(press(&mut p, KeyCode::Enter)), "stay");
        assert!(p.note.contains("0:05 0:20"));
        write(&mut p, "0:20 0:05");
        assert_eq!(ran(press(&mut p, KeyCode::Enter)), "stay");
        for _ in 0..5 {
            press(&mut p, KeyCode::Backspace);
        }
        assert_eq!(ran(press(&mut p, KeyCode::Enter)), "trim demo.mp4 0:20");
    }

    #[test]
    fn jobs_without_a_value_start_at_once() {
        let mut p = picker(&["demo.mp4"]);
        press(&mut p, KeyCode::Enter);
        write(&mut p, "mute");
        assert_eq!(ran(press(&mut p, KeyCode::Enter)), "mute demo.mp4");
    }

    #[test]
    fn esc_goes_back() {
        let mut p = picker(&["demo.mp4"]);
        press(&mut p, KeyCode::Enter);
        press(&mut p, KeyCode::Enter);
        press(&mut p, KeyCode::Esc);
        assert!(matches!(p.stage, Stage::Jobs));
        press(&mut p, KeyCode::Esc);
        assert!(matches!(p.stage, Stage::Files));
        assert_eq!(ran(press(&mut p, KeyCode::Esc)), "quit");
    }

    /// Every value on offer is one that the command line takes.
    #[test]
    fn values_fit_the_jobs() {
        for i in JOBS {
            for (v, _) in i.ask.map_or(&[][..], |a| a.1) {
                let ok = match i.job {
                    "small" | "gif" if v.is_empty() => true,
                    "small" => args::size(v).is_some(),
                    "resize" => args::geometry(v).is_some(),
                    "convert" => *v == "mp4" || args::IMAGE_FORMATS.contains(v),
                    "sound" => args::sound_format(v).is_some(),
                    _ => false,
                };
                assert!(ok, "{} {v}", i.job);
            }
        }
    }
}
