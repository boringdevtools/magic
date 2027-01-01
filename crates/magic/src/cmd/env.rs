//! `magic env` (ee): pick or name a file in `~/.config/envvars` and print shell
//! code on stdout for the v2 shell wrapper to eval. Encrypted files (`<name>.age`)
//! are decrypted in memory and printed; plain files get a `source '<path>'` line
//! plus a warning. Everything else goes to stderr; the TUI draws on /dev/tty.

mod cli;
mod crypt;
pub(crate) mod diag;
mod edit;
pub(crate) mod emit;
mod exec;
mod key;
mod keycmd;
mod keyring;
mod manage;
mod mask;
mod migrate;
#[cfg(feature = "onepassword")]
mod op;
mod rotate;
pub(crate) mod store;
#[cfg(feature = "onepassword")]
mod sync;
mod unlock;

#[cfg(test)]
pub(crate) use emit::STALE_LINE;

use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::Line;
use zeroize::Zeroizing;

use crate::tui::util::{
    filter_by_substring, increment_count, load_counts, load_history, mru_order, record_usage,
    shell_quote, usage_entries,
};
use crate::tui::{
    ListNav, Screen, Tty, body_height, is_ctrl, read_key, report_screen, row_line, scroll_key,
    tty_message,
};
use cli::{Command, FromSrc, KeyCmd};
use emit::Wrap;
pub(crate) use emit::{EeError, Exit};
use key::MasterKey;
use store::{Config, Entry, FailPoint, Kind, Paths};
use unlock::{Prompt, TtyPrompt};

const HISTORY_FILE: &str = ".ee_history";
const COUNTS_FILE: &str = ".ee_counts";
const MIGRATE_ASKED: &str = ".ee_migrate_asked";
const KEYID_FILE: &str = ".ee_keyid";

/// What every command needs.
pub struct Ctx {
    pub paths: Paths,
    pub cfg: Config,
    pub entries: Vec<Entry>,
    pub wrap: Wrap,
}

impl Ctx {
    fn reload(&mut self) {
        if let Ok((entries, _)) = store::list(&self.paths.store) {
            self.entries = entries;
        }
    }

    fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
    }

    fn plain_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.kind == Kind::Plain)
            .count()
    }

    /// Id of the key the store uses: config first, then `.ee_keyid`.
    fn store_key_id(&self) -> String {
        self.cfg
            .keyid
            .clone()
            .or_else(|| {
                fs::read_to_string(self.paths.store.join(KEYID_FILE))
                    .ok()
                    .map(|s| s.trim().to_string())
            })
            .unwrap_or_else(|| "unknown".into())
    }
}

fn switch(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1")
}

/// A controlling terminal can be opened (`MAGIC_EE_NO_TTY=1` pretends it cannot).
fn interactive() -> bool {
    !switch("MAGIC_EE_NO_TTY") && fs::File::open("/dev/tty").is_ok()
}

/// What to do with a plain file.
#[derive(Debug, PartialEq, Eq)]
enum PlainAct {
    /// Warning and the `ee migrate` hint, then the `source` line.
    Hint,
    AskAll,
    AskOne,
    Migrate,
    /// `source` line and a warning.
    SourcePlain,
}

fn plain_action(interactive: bool, asked: bool, answer: Option<bool>) -> PlainAct {
    match (interactive, asked, answer) {
        (false, _, _) => PlainAct::Hint,
        (true, _, Some(true)) => PlainAct::Migrate,
        (true, _, Some(false)) => PlainAct::SourcePlain,
        (true, false, None) => PlainAct::AskAll,
        (true, true, None) => PlainAct::AskOne,
    }
}

/// `[Y/n]` through the prompt; anything but the first option is "no".
fn ask_yes(prompt: &dyn Prompt, question: &str) -> bool {
    matches!(prompt.choose(question, &["yes", "no"]), Ok(Some(0)))
}

fn filter_files<'a>(files: &'a [String], query: &str) -> Vec<&'a String> {
    filter_by_substring(files, query, |f| f.as_str())
}

/// Text after the name in a picker row.
fn row_suffix(kind: Kind) -> &'static str {
    match kind {
        Kind::Plain => "plain",
        Kind::Age => "",
    }
}

enum Mode {
    List,
    /// Lines of the previewed file (plaintext: zeroized when the mode ends).
    Preview(Vec<Zeroizing<String>>),
    /// Delete confirmation for the named file.
    Confirm(String),
    Report,
}

/// What a key means in a mode.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Act {
    None,
    Quit,
    Source,
    New,
    Edit,
    ConfirmDelete,
    Delete,
    Back,
    ToggleReveal,
    NeedUnlock,
    Preview,
    Report,
}

/// `row`: kind of the selected row; `have_key`: a master key is held.
fn key_action(mode: &Mode, k: &KeyEvent, row: Option<Kind>, have_key: bool) -> Act {
    match mode {
        Mode::Confirm(_) => {
            if k.code == KeyCode::Char('y') {
                Act::Delete
            } else {
                Act::Back
            }
        }
        Mode::Report => match k.code {
            KeyCode::Esc | KeyCode::Left => Act::Back,
            _ => Act::None,
        },
        Mode::Preview(_) => match k.code {
            KeyCode::Esc | KeyCode::Left => Act::Back,
            KeyCode::Enter => Act::Source,
            KeyCode::Char('v') if !k.modifiers.contains(KeyModifiers::CONTROL) => Act::ToggleReveal,
            _ if is_ctrl(k, 'e') => Act::Edit,
            _ if is_ctrl(k, 'd') => Act::ConfirmDelete,
            _ if is_ctrl(k, 'r') => Act::Report,
            _ => Act::None,
        },
        Mode::List => match k.code {
            KeyCode::Esc => Act::Quit,
            KeyCode::Enter => Act::Source,
            KeyCode::Right => match row {
                None => Act::None,
                Some(Kind::Plain) => Act::Preview,
                Some(Kind::Age) if have_key => Act::Preview,
                Some(Kind::Age) => Act::NeedUnlock,
            },
            _ if is_ctrl(k, 'n') => Act::New,
            _ if is_ctrl(k, 'e') && row.is_some() => Act::Edit,
            _ if is_ctrl(k, 'd') && row.is_some() => Act::ConfirmDelete,
            _ if is_ctrl(k, 'r') => Act::Report,
            _ => Act::None,
        },
    }
}

struct App {
    files: Vec<String>,
    /// Names of plain (unencrypted) rows.
    plain: HashSet<String>,
    nav: ListNav,
    mode: Mode,
    preview_scroll: usize,
    report_scroll: usize,
    /// Unlocked on first need; dropped (zeroized) with the picker.
    keys: Option<Vec<MasterKey>>,
    reveal: bool,
}

impl App {
    fn new(files: Vec<String>) -> Self {
        App {
            files,
            plain: HashSet::new(),
            nav: ListNav::default(),
            mode: Mode::List,
            preview_scroll: 0,
            report_scroll: 0,
            keys: None,
            reveal: false,
        }
    }

    fn filtered(&self) -> Vec<&String> {
        filter_files(&self.files, &self.nav.query)
    }

    fn selected(&self) -> Option<String> {
        self.filtered()
            .get(self.nav.selection)
            .map(|s| s.to_string())
    }

    fn row_kind(&self) -> Option<Kind> {
        self.selected().map(|n| {
            if self.plain.contains(&n) {
                Kind::Plain
            } else {
                Kind::Age
            }
        })
    }

    /// Reloads names and kinds from the context after a change.
    fn refresh(&mut self, ctx: &Ctx) {
        let names: Vec<String> = ctx.entries.iter().map(|e| e.name.clone()).collect();
        self.files = mru_order(&names, &load_history(&ctx.paths.store.join(HISTORY_FILE)));
        self.plain = ctx
            .entries
            .iter()
            .filter(|e| e.kind == Kind::Plain)
            .map(|e| e.name.clone())
            .collect();
    }
}

/// Runs `f` with the terminal back in normal mode; an error is shown until Enter.
fn suspended(tty: &mut Tty, f: impl FnOnce() -> Result<(), EeError>) -> io::Result<()> {
    tty.suspend()?;
    if let Err(e) = f() {
        eprintln!("ee: {}\n[press enter]", e.msg);
        let _ = read_tty_line();
    }
    tty.resume()
}

/// One line typed on the controlling terminal.
fn read_tty_line() -> io::Result<String> {
    let mut s = String::new();
    BufReader::new(fs::File::open("/dev/tty")?).read_line(&mut s)?;
    Ok(s.trim().to_string())
}

fn new_in_picker(ctx: &mut Ctx) -> Result<(), EeError> {
    eprint!("new file name: ");
    let name = read_tty_line().map_err(err_io)?;
    if name.is_empty() {
        return Ok(());
    }
    if !store::new_target_name(&name) {
        return Err(EeError::new(
            Exit::Usage,
            format!("{name:?} is not a usable name"),
        ));
    }
    edit::run_new(ctx, &name)?;
    ctx.reload();
    Ok(())
}

/// Preview lines of `name`; age files are decrypted with `keys`.
fn preview_lines(ctx: &Ctx, name: &str, kind: Kind, keys: &[MasterKey]) -> Vec<Zeroizing<String>> {
    match kind {
        Kind::Plain => match fs::read(ctx.paths.store.join(name)).map(Zeroizing::new) {
            Ok(b) => match std::str::from_utf8(&b) {
                Ok(t) => t.lines().map(|l| Zeroizing::new(l.to_string())).collect(),
                Err(_) => vec![Zeroizing::new("(not text)".into())],
            },
            Err(e) => vec![Zeroizing::new(format!("(error reading file: {e})"))],
        },
        Kind::Age => {
            let bytes = match fs::read(ctx.paths.store.join(format!("{name}.age"))) {
                Ok(b) => b,
                Err(e) => return vec![Zeroizing::new(format!("(error reading file: {e})"))],
            };
            match crypt::open(name, &bytes, keys) {
                Ok((c, _)) => match std::str::from_utf8(&c) {
                    Ok(t) => t.lines().map(|l| Zeroizing::new(l.to_string())).collect(),
                    Err(_) => vec![Zeroizing::new("(not text; use ee decrypt)".into())],
                },
                Err(e) => {
                    let id = keys.first().map(|k| k.id()).unwrap_or_default();
                    vec![Zeroizing::new(format!(
                        "({})",
                        unlock::explain(&e, &ctx.store_key_id(), &id)
                    ))]
                }
            }
        }
    }
}

/// The picker. Enter returns the chosen name; `^n ^e ^d` change the store.
fn pick(ctx: &mut Ctx, prompt: &dyn Prompt) -> io::Result<Option<String>> {
    let cnt_path = ctx.paths.store.join(COUNTS_FILE);
    let mut tty = Tty::open()?;
    let mut app = App::new(vec![]);
    app.refresh(ctx);

    loop {
        let (w, h) = tty.size()?;
        let pal = tty.pal;
        let screen = match &app.mode {
            Mode::List | Mode::Confirm(_) => {
                let len = app.filtered().len();
                app.nav.clamp_selection(len);
                app.nav.adjust_scroll(body_height(h));
                let rows: Vec<Line> = app
                    .filtered()
                    .iter()
                    .enumerate()
                    .skip(app.nav.scroll_offset)
                    .take(body_height(h))
                    .map(|(i, n)| {
                        let kind = if app.plain.contains(*n) {
                            Kind::Plain
                        } else {
                            Kind::Age
                        };
                        row_line(&pal, n, row_suffix(kind), i == app.nav.selection)
                    })
                    .collect();
                let footer = match &app.mode {
                    Mode::Confirm(n) => format!("  delete {n}? y = yes, any other key = no"),
                    _ => "  ↑↓ navigate  → preview  enter source  ^n new  ^e edit  ^d delete  ^r report  esc quit".into(),
                };
                Screen {
                    header: app.nav.header(&pal),
                    rows,
                    footer,
                    cursor: Some(app.nav.cursor_col()),
                }
            }
            Mode::Preview(lines) => {
                let max = (w as usize).saturating_sub(4);
                let masked = if app.reveal {
                    vec![]
                } else {
                    let refs: Vec<&str> = lines.iter().map(|l| l.as_str()).collect();
                    mask::mask_lines(&refs)
                };
                let rows = (app.preview_scroll..lines.len())
                    .take(body_height(h))
                    .map(|i| {
                        if app.reveal {
                            // plaintext: built in a zeroizing buffer (ratatui keeps its own copy)
                            let mut z = Zeroizing::new(String::from("  "));
                            z.extend(lines[i].chars().take(max));
                            Line::raw(z.to_string())
                        } else {
                            Line::raw(format!(
                                "  {}",
                                masked[i].chars().take(max).collect::<String>()
                            ))
                        }
                    })
                    .collect();
                let state = if app.reveal { "shown" } else { "masked" };
                Screen {
                    header: Line::styled(
                        format!("  {} ({state})", app.selected().unwrap_or_default()),
                        pal.bold,
                    ),
                    rows,
                    footer: "  ← esc back  ↑↓ scroll  v reveal  enter source  ^e edit  ^d delete  ^r report".into(),
                    cursor: None,
                }
            }
            Mode::Report => {
                let counts = load_counts(&cnt_path);
                let entries = usage_entries(&app.files, &counts, false);
                report_screen(&pal, "Source report", &entries, app.report_scroll, w, h)
            }
        };
        tty.draw(&screen)?;

        let Some(k) = read_key()? else { continue };
        if is_ctrl(&k, 'c') {
            return Ok(None);
        }
        let act = key_action(&app.mode, &k, app.row_kind(), app.keys.is_some());
        match act {
            Act::Quit => return Ok(None),
            Act::Source => {
                if let Some(name) = app.selected() {
                    return Ok(Some(name));
                }
            }
            Act::Back => {
                app.mode = Mode::List;
                app.reveal = false;
            }
            Act::ToggleReveal => app.reveal = !app.reveal,
            Act::Report => {
                app.mode = Mode::Report;
                app.report_scroll = 0;
            }
            Act::NeedUnlock | Act::Preview => {
                let (Some(name), Some(kind)) = (app.selected(), app.row_kind()) else {
                    continue;
                };
                if act == Act::NeedUnlock {
                    let mut got = None;
                    suspended(&mut tty, || {
                        got = Some(unlock_keys(ctx, prompt)?);
                        Ok(())
                    })?;
                    app.keys = got;
                    if app.keys.is_none() {
                        continue;
                    }
                }
                let keys = app.keys.as_deref().unwrap_or(&[]);
                app.mode = Mode::Preview(preview_lines(ctx, &name, kind, keys));
                app.preview_scroll = 0;
                app.reveal = false;
            }
            Act::New => {
                suspended(&mut tty, || new_in_picker(ctx))?;
                app.refresh(ctx);
            }
            Act::Edit => {
                if let Some(name) = app.selected() {
                    let held = app.keys.as_deref();
                    suspended(&mut tty, || edit::run_edit_with(ctx, &name, held))?;
                    app.refresh(ctx);
                    app.mode = Mode::List;
                    app.reveal = false;
                }
            }
            Act::ConfirmDelete => {
                if let Some(name) = app.selected() {
                    app.mode = Mode::Confirm(name);
                    app.reveal = false;
                }
            }
            Act::Delete => {
                if let Mode::Confirm(name) = std::mem::replace(&mut app.mode, Mode::List) {
                    suspended(&mut tty, || manage::run_rm(ctx, &name))?;
                    app.refresh(ctx);
                }
            }
            Act::None => match &app.mode {
                Mode::Preview(lines) => {
                    let total = lines.len();
                    if matches!(k.code, KeyCode::Up | KeyCode::Down) {
                        scroll_key(&k, &mut app.preview_scroll, total, h);
                    }
                }
                Mode::Report => {
                    let total = app.files.len();
                    scroll_key(&k, &mut app.report_scroll, total, h);
                }
                _ => {
                    let len = app.filtered().len();
                    if app.nav.handle(&k, len) {
                        app.nav.clamp_selection(app.filtered().len());
                    }
                }
            },
        }
    }
}

fn source_line(path: &Path) -> String {
    format!("source {}", shell_quote(&path.to_string_lossy()))
}

fn err_io(e: io::Error) -> EeError {
    EeError::new(Exit::Error, e.to_string())
}

/// Runs the unlock chain; no key printed anywhere.
fn unlock_keys(ctx: &Ctx, prompt: &dyn Prompt) -> Result<Vec<MasterKey>, EeError> {
    let chain = unlock::default_chain(&ctx.paths, &ctx.cfg, prompt);
    let refs: Vec<&dyn unlock::KeySource> = chain.iter().map(|b| &**b as _).collect();
    let cache = unlock::default_cache(ctx.cfg.cache_ttl_min);
    unlock::unlock(
        &refs,
        &*cache,
        ctx.cfg.keyid.as_deref(),
        ctx.cfg.cache_ttl_min,
    )
    .map_err(unlock_error)
}

/// Locked = exit 3; a broken source that stops the chain = exit 1.
fn unlock_error(e: unlock::UnlockError) -> EeError {
    let code = match e {
        unlock::UnlockError::Locked { .. } => Exit::Locked,
        unlock::UnlockError::Stopped { .. } => Exit::Error,
    };
    EeError::new(code, e.to_string())
}

/// Decrypts the stored file of `name` with the unlocked keys.
fn open_entry(ctx: &Ctx, name: &str, prompt: &dyn Prompt) -> Result<Zeroizing<Vec<u8>>, EeError> {
    let bytes = fs::read(ctx.paths.store.join(format!("{name}.age"))).map_err(err_io)?;
    let keys = unlock_keys(ctx, prompt)?;
    open_with(ctx, name, &bytes, &keys)
}

/// Decrypts `bytes` (the stored file of `name`) with `keys`.
fn open_with(
    ctx: &Ctx,
    name: &str,
    bytes: &[u8],
    keys: &[MasterKey],
) -> Result<Zeroizing<Vec<u8>>, EeError> {
    match crypt::open(name, bytes, keys) {
        Ok((content, _)) => Ok(content),
        Err(e) => {
            let msg = unlock::explain(&e, &ctx.store_key_id(), &keys[0].id());
            Err(EeError {
                msg,
                ..EeError::from(e)
            })
        }
    }
}

fn mark_sourced(name: &str, interactive: bool) {
    if interactive {
        tty_message(&format!("\u{2713} sourced {name}"));
    } else {
        eprintln!("sourced {name}");
    }
}

fn source_age(
    ctx: &Ctx,
    name: &str,
    prompt: &dyn Prompt,
    interactive: bool,
) -> Result<(), EeError> {
    match ctx.wrap {
        Wrap::Stale => {
            println!("{}", emit::STALE_LINE);
            return Ok(());
        }
        Wrap::Tty => {
            return Err(EeError::new(
                Exit::Usage,
                format!(
                    "not run through the shell wrapper (add `eval \"$(magic init bash)\"` \
                     to your rc file; zsh and fish likewise); use `ee decrypt {name}` to print"
                ),
            ));
        }
        Wrap::V2 => {}
    }
    let content = open_entry(ctx, name, prompt)?;
    if content.contains(&0) || std::str::from_utf8(&content).is_err() {
        return Err(EeError::new(
            Exit::Error,
            format!("not shell text; use ee decrypt {name}"),
        ));
    }
    emit::emit(&content, &mut io::stdout().lock()).map_err(err_io)?;
    mark_sourced(name, interactive);
    Ok(())
}

fn source_plain(
    ctx: &mut Ctx,
    name: &str,
    prompt: &dyn Prompt,
    interactive: bool,
) -> Result<(), EeError> {
    let asked = ctx.paths.store.join(MIGRATE_ASKED).exists();
    match plain_action(interactive, asked, None) {
        PlainAct::Hint => eprintln!(
            "warning: {name} is not encrypted; run `ee migrate` to encrypt all plain files"
        ),
        PlainAct::AskAll | PlainAct::AskOne => {
            let yes = ask_yes(prompt, &format!("encrypt {name} now? [Y/n]"));
            if plain_action(true, true, Some(yes)) == PlainAct::Migrate {
                match migrate::one(ctx, name) {
                    Ok(()) => {
                        ctx.reload();
                        return source_age(ctx, name, prompt, interactive);
                    }
                    Err(e) => eprintln!("ee: {}", e.msg),
                }
            }
            eprintln!("warning: {name} is not encrypted");
        }
        PlainAct::Migrate | PlainAct::SourcePlain => {}
    }
    let path = ctx.paths.store.join(name);
    if ctx.wrap == Wrap::Tty {
        crate::tui::util::warn_if_not_wrapped();
    }
    println!("{}", source_line(&path));
    mark_sourced(name, interactive);
    Ok(())
}

/// One sourcing path for `ee <name>`, `ee use` and the picker.
fn source_name(
    ctx: &mut Ctx,
    name: &str,
    prompt: &dyn Prompt,
    interactive: bool,
) -> Result<(), EeError> {
    let Some(kind) = ctx.entry(name).map(|e| e.kind) else {
        return Err(EeError::new(
            Exit::Error,
            format!("no env file named {name:?} (try `ee ls`)"),
        ));
    };
    match kind {
        Kind::Age => source_age(ctx, name, prompt, interactive)?,
        Kind::Plain => source_plain(ctx, name, prompt, interactive)?,
    }
    let dir = &ctx.paths.store;
    record_usage(&dir.join(HISTORY_FILE), name);
    increment_count(&dir.join(COUNTS_FILE), name);
    Ok(())
}

/// Once per store: offer to encrypt all plain files (interactive runs only).
fn maybe_ask_all(ctx: &mut Ctx, prompt: &dyn Prompt) {
    let n = ctx.plain_count();
    if n == 0 || ctx.paths.store.join(MIGRATE_ASKED).exists() {
        return;
    }
    if ask_yes(prompt, &format!("{n} plain files; encrypt all now? [Y/n]")) {
        if let Err(e) = migrate::run(ctx, false, false) {
            eprintln!("ee: {}", e.msg);
        }
        ctx.reload();
    }
    let _ = store::write_state(&ctx.paths.store, MIGRATE_ASKED, "1\n");
}

/// The first key a store sees becomes its recorded key id.
fn record_key_id(ctx: &mut Ctx, key: &MasterKey) {
    if ctx.cfg.keyid.is_some() {
        return;
    }
    let id = key.id();
    ctx.cfg.keyid = Some(id.clone());
    let _ = store::write_state(&ctx.paths.store, "config.json", &ctx.cfg.to_json());
    let _ = store::write_state(&ctx.paths.store, KEYID_FILE, &format!("{id}\n"));
}

fn new_from(ctx: &mut Ctx, name: &str, src: &FromSrc, prompt: &dyn Prompt) -> Result<(), EeError> {
    let os = keycmd::store_from_env();
    keycmd::ensure_key(ctx, prompt, os.as_deref())?;
    if ctx.entry(name).is_some() {
        return Err(EeError::new(Exit::Error, format!("{name} already exists")));
    }
    let mut content = Zeroizing::new(Vec::new());
    let limit = crypt::MAX_LEN as u64 + 1;
    match src {
        FromSrc::Stdin => io::stdin().lock().take(limit).read_to_end(&mut content),
        FromSrc::File(f) => fs::File::open(f).and_then(|f| f.take(limit).read_to_end(&mut content)),
    }
    .map_err(err_io)?;
    seal_new(ctx, name, &content, &|c| unlock_keys(c, prompt))?;
    eprintln!("created {name}");
    Ok(())
}

/// How `read_secret_in` / `write_secret_in` get the keys (tests inject a chain).
type Unlocker<'a> = &'a dyn Fn(&Ctx) -> Result<Vec<MasterKey>, EeError>;

/// The tail of `ee new`: unlock, lock the name, refuse an existing file, seal,
/// write atomically, record the key id.
fn seal_new(ctx: &mut Ctx, name: &str, content: &[u8], keys: Unlocker) -> Result<(), EeError> {
    let keys = keys(ctx)?;
    let _lock = store::lock(&ctx.paths.store, name)
        .map_err(|e| EeError::new(Exit::Error, format!("{name}: {e}")))?;
    let file = format!("{name}.age");
    if ctx.paths.store.join(&file).exists() {
        return Err(EeError::new(Exit::Error, format!("{name} already exists")));
    }
    let sealed = crypt::seal(name, content, &keys[0])?;
    store::atomic_write(&ctx.paths.store, &file, &sealed, FailPoint::None).map_err(err_io)?;
    record_key_id(ctx, &keys[0]);
    Ok(())
}

/// `ee decrypt` without stdout: the plain content of the stored file `name`.
fn read_secret_in(ctx: &Ctx, name: &str, keys: Unlocker) -> Result<Zeroizing<Vec<u8>>, EeError> {
    if !cli::name_ok(name) {
        return Err(EeError::new(Exit::Usage, format!("invalid name {name:?}")));
    }
    match ctx.entry(name).map(|e| e.kind) {
        None => Err(EeError::new(
            Exit::Error,
            format!("no env file named {name:?}"),
        )),
        Some(Kind::Plain) => Err(EeError::new(
            Exit::Error,
            format!("{name} is not encrypted (run ee migrate)"),
        )),
        Some(Kind::Age) => {
            let bytes = fs::read(ctx.paths.store.join(format!("{name}.age"))).map_err(err_io)?;
            let keys = keys(ctx)?;
            open_with(ctx, name, &bytes, &keys)
        }
    }
}

/// `ee new <name> --from` with `data` as the content; never overwrites.
fn write_secret_in(ctx: &mut Ctx, name: &str, data: &[u8], keys: Unlocker) -> Result<(), EeError> {
    if !cli::name_ok(name) || !store::new_target_name(name) {
        return Err(EeError::new(Exit::Usage, format!("invalid name {name:?}")));
    }
    if ctx.entry(name).is_some() {
        return Err(EeError::new(Exit::Error, format!("{name} already exists")));
    }
    seal_new(ctx, name, data, keys)
}

/// Overwrites the stored file `name`; the old content must be readable with the same key.
fn replace_secret_in(ctx: &Ctx, name: &str, data: &[u8], keys: Unlocker) -> Result<(), EeError> {
    read_secret_in(ctx, name, keys)?;
    let keys = keys(ctx)?;
    let _lock = store::lock(&ctx.paths.store, name)
        .map_err(|e| EeError::new(Exit::Error, format!("{name}: {e}")))?;
    let sealed = crypt::seal(name, data, &keys[0])?;
    let file = format!("{name}.age");
    store::atomic_write(&ctx.paths.store, &file, &sealed, FailPoint::None).map_err(err_io)
}

/// The store context `dispatch` builds: paths, mode 0700, stale temp sweep, config, entries.
fn setup() -> Result<Ctx, EeError> {
    let paths = Paths::from_env().ok_or_else(|| EeError::new(Exit::Error, "HOME is not set"))?;
    store::ensure_store_mode(&paths.store).map_err(err_io)?;
    let _ = store::sweep_tmp(&paths.store, Duration::from_secs(3600));
    edit::wipe_stale_default();
    let cfg = Config::load(&paths.store).map_err(|m| EeError::new(Exit::Error, m))?;
    let (entries, warnings) = store::list(&paths.store).map_err(err_io)?;
    for w in warnings {
        eprintln!("warning: {w}");
    }
    let wrap = emit::wrap_state(
        std::env::var("MAGIC_EE_WRAP").ok().as_deref(),
        io::stdout().is_terminal(),
    );
    Ok(Ctx {
        paths,
        cfg,
        entries,
        wrap,
    })
}

/// Whether there is an ee file `name`; asks for no key.
pub(crate) fn has_secret(name: &str) -> bool {
    cli::name_ok(name)
        && Paths::from_env().is_some_and(|p| p.store.join(format!("{name}.age")).is_file())
}

/// Plain content of the ee file `name` for other commands (`magic drive`), with the
/// same refresh and unlock chain as `ee decrypt`. Locked key = `Exit::Locked` (3).
/// Does not call `unlock::harden` (its umask 077 would leak into the caller's children).
pub(crate) fn read_secret(name: &str) -> Result<Zeroizing<Vec<u8>>, EeError> {
    #[allow(unused_mut)]
    let mut ctx = setup()?;
    #[cfg(feature = "onepassword")]
    if sync::refresh(&ctx) {
        ctx.reload();
    }
    read_secret_in(&ctx, name, &|c| unlock_keys(c, &TtyPrompt))
}

/// Stores `data` as the new ee file `name`, as `ee new <name> --from` does (key setup on a
/// tty, refuses an existing file, auto-sync when `op.auto_sync` is on). Locked = exit 3.
pub(crate) fn write_secret(name: &str, data: &[u8]) -> Result<(), EeError> {
    put_secret(name, data, false)
}

/// Like `write_secret`, but a stored file `name` gets the new content.
pub(crate) fn replace_secret(name: &str, data: &[u8]) -> Result<(), EeError> {
    put_secret(name, data, true)
}

fn put_secret(name: &str, data: &[u8], replace: bool) -> Result<(), EeError> {
    let mut ctx = setup()?;
    let prompt = TtyPrompt;
    let os = keycmd::store_from_env();
    keycmd::ensure_key(&mut ctx, &prompt, os.as_deref())?;
    #[cfg(feature = "onepassword")]
    let before = auto_on(&ctx).then(|| sync::snapshot(&ctx));
    if replace && has_secret(name) {
        replace_secret_in(&ctx, name, data, &|c| unlock_keys(c, &prompt))?;
    } else {
        write_secret_in(&mut ctx, name, data, &|c| unlock_keys(c, &prompt))?;
    }
    #[cfg(feature = "onepassword")]
    if let Some(before) = before {
        ctx.reload();
        if !sync::auto(&ctx, &sync::changed_names(&before, &sync::snapshot(&ctx))) {
            sync::remind(&ctx);
        }
    }
    Ok(())
}

fn list(ctx: &Ctx) -> Exit {
    let mut plain = vec![];
    for e in &ctx.entries {
        match e.kind {
            Kind::Age => eprintln!("{}", e.name),
            Kind::Plain => {
                eprintln!("{}  plain", e.name);
                plain.push(&e.name);
            }
        }
    }
    for n in &plain {
        eprintln!("error: plain file {n} (run ee migrate)");
    }
    if plain.is_empty() {
        Exit::Ok
    } else {
        Exit::Error
    }
}

fn decrypt(ctx: &Ctx, name: &str, prompt: &dyn Prompt) -> Result<(), EeError> {
    match ctx.entry(name).map(|e| e.kind) {
        None => Err(EeError::new(
            Exit::Error,
            format!("no env file named {name:?}"),
        )),
        Some(Kind::Plain) => Err(EeError::new(
            Exit::Error,
            format!("{name} is not encrypted (run ee migrate)"),
        )),
        Some(Kind::Age) => {
            let content = open_entry(ctx, name, prompt)?;
            let mut out = io::stdout().lock();
            out.write_all(&content).map_err(err_io)?;
            out.flush().map_err(err_io)
        }
    }
}

/// The picker over the store; `None`: cancelled.
fn pick_name(ctx: &mut Ctx, prompt: &dyn Prompt) -> Result<Option<String>, EeError> {
    if ctx.entries.is_empty() {
        eprintln!("No env files in ~/.config/envvars");
        std::process::exit(1);
    }
    pick(ctx, prompt).map_err(err_io)
}

fn not_implemented() -> EeError {
    EeError::new(Exit::Usage, "not implemented")
}

fn dispatch(cmd: Command) -> Result<Exit, EeError> {
    let mut ctx = setup()?;
    let prompt = TtyPrompt;
    let interactive = interactive();
    #[cfg(feature = "onepassword")]
    let auto_before = auto_snapshot(&cmd, &ctx);
    match cmd {
        Command::Help => eprintln!("{}", cli::USAGE),
        Command::Pick => {
            if !interactive {
                return Err(EeError::new(
                    Exit::Error,
                    "no terminal to pick on; use `ee <name>`",
                ));
            }
            maybe_ask_all(&mut ctx, &prompt);
            if let Some(name) = pick_name(&mut ctx, &prompt)? {
                source_name(&mut ctx, &name, &prompt, true)?;
            }
        }
        Command::Use(name) => {
            if interactive {
                maybe_ask_all(&mut ctx, &prompt);
            }
            source_name(&mut ctx, &name, &prompt, interactive)?;
        }
        Command::New { name, from: None } => edit::run_new(&mut ctx, &name)?,
        Command::New {
            name,
            from: Some(src),
        } => new_from(&mut ctx, &name, &src, &prompt)?,
        Command::Edit(None) if interactive => {
            maybe_ask_all(&mut ctx, &prompt);
            if let Some(name) = pick_name(&mut ctx, &prompt)? {
                edit::run_edit(&mut ctx, Some(&name))?;
            }
        }
        Command::Edit(name) => edit::run_edit(&mut ctx, name.as_deref())?,
        Command::Rm(name) => manage::run_rm(&mut ctx, &name)?,
        Command::Mv(a, b) => manage::run_mv(&mut ctx, &a, &b)?,
        Command::Ls => {
            #[cfg(feature = "onepassword")]
            if sync::refresh(&ctx) {
                ctx.reload();
            }
            let code = list(&ctx);
            #[cfg(feature = "onepassword")]
            sync::remind(&ctx);
            return Ok(code);
        }
        Command::Show { .. } => return Err(not_implemented()),
        Command::Decrypt(name) => {
            #[cfg(feature = "onepassword")]
            if sync::refresh(&ctx) {
                ctx.reload();
            }
            decrypt(&ctx, &name, &prompt)?
        }
        Command::Exec { names, cmd } => {
            #[cfg(feature = "onepassword")]
            if sync::refresh(&ctx) {
                ctx.reload();
            }
            exec::run(&ctx, &names, &cmd)?
        }
        Command::Key(KeyCmd::Rotate { passphrase_stdin }) => {
            rotate::run(&mut ctx, passphrase_stdin, &prompt)?
        }
        #[cfg(feature = "onepassword")]
        Command::Key(KeyCmd::Store { op: true }) => {
            let cache = unlock::default_cache(ctx.cfg.cache_ttl_min);
            op::run_key_store(&mut ctx, &prompt, &*cache)?
        }
        #[cfg(not(feature = "onepassword"))]
        Command::Key(KeyCmd::Store { op: true }) => {
            return Err(EeError::new(
                Exit::Error,
                "ee key store --op needs a build with the onepassword feature",
            ));
        }
        Command::Key(k) => {
            let cache = unlock::default_cache(ctx.cfg.cache_ttl_min);
            let os = keycmd::store_from_env();
            keycmd::run(&mut ctx, k, &prompt, os.as_deref(), &*cache)?
        }
        Command::Lock => keycmd::lock(&ctx, &*unlock::default_cache(ctx.cfg.cache_ttl_min))?,
        Command::Migrate {
            dry_run,
            keep_plain,
        } => migrate::run(&ctx, dry_run, keep_plain)?,
        #[cfg(feature = "onepassword")]
        Command::Sync { dry_run, yes } => sync::run(&ctx, dry_run, yes)?,
        #[cfg(feature = "onepassword")]
        Command::Restore { name } => sync::restore(&ctx, name.as_deref())?,
        #[cfg(feature = "onepassword")]
        Command::Op(cmd) => match cmd {
            cli::OpCmd::Setup {
                vault,
                account,
                no_key,
            } => {
                let cache = unlock::default_cache(ctx.cfg.cache_ttl_min);
                op::run_setup(&mut ctx, vault, account, no_key, &prompt, &*cache)?
            }
            cli::OpCmd::Status { remote } => op::run_status(&ctx, remote)?,
            cli::OpCmd::Off => op::run_off(&mut ctx)?,
        },
        #[cfg(not(feature = "onepassword"))]
        Command::Op(_) => {
            return Err(EeError::new(
                Exit::Error,
                "ee op needs a build with the onepassword feature",
            ));
        }
        #[cfg(not(feature = "onepassword"))]
        Command::Restore { .. } => {
            return Err(EeError::new(
                Exit::Error,
                "ee restore needs a build with the onepassword feature",
            ));
        }
        #[cfg(not(feature = "onepassword"))]
        Command::Sync { .. } => {
            return Err(EeError::new(
                Exit::Error,
                "ee sync needs a build with the onepassword feature",
            ));
        }
    }
    #[cfg(feature = "onepassword")]
    if let Some(before) = auto_before {
        ctx.reload();
        if !sync::auto(&ctx, &sync::changed_names(&before, &sync::snapshot(&ctx))) {
            sync::remind(&ctx);
        }
    }
    Ok(Exit::Ok)
}

/// Local ciphertext hashes before a store-changing command when `op.auto_sync`
/// is on; never for the sourcing path or read-only commands.
#[cfg(feature = "onepassword")]
fn auto_snapshot(cmd: &Command, ctx: &Ctx) -> Option<std::collections::BTreeMap<String, String>> {
    let writes = matches!(
        cmd,
        Command::New { .. }
            | Command::Edit(_)
            | Command::Rm(_)
            | Command::Mv(..)
            | Command::Migrate { .. }
            | Command::Key(KeyCmd::Rotate { .. })
    );
    (writes && auto_on(ctx)).then(|| sync::snapshot(ctx))
}

/// `op.auto_sync` is on in the store config.
#[cfg(feature = "onepassword")]
fn auto_on(ctx: &Ctx) -> bool {
    op::OpSettings::from_config(ctx.cfg.op.as_ref()).is_ok_and(|s| s.auto_sync)
}

pub fn run(args: Vec<String>) -> Result<()> {
    unlock::harden();
    let cmd = match cli::parse(&args) {
        Ok(c) => c,
        Err(cli::Usage(m)) => {
            eprintln!("ee: {m}\n{}", cli::USAGE);
            std::process::exit(Exit::Usage.code());
        }
    };
    match dispatch(cmd) {
        Ok(Exit::Ok) => Ok(()),
        Ok(code) => std::process::exit(code.code()),
        Err(e) => {
            eprintln!("ee: {}", e.msg);
            std::process::exit(e.code.code());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_line_quotes_path() {
        assert_eq!(
            source_line(Path::new("/h/my envs/a'b")),
            "source '/h/my envs/a'\\''b'"
        );
    }

    #[test]
    fn filter_files_is_case_insensitive_substring() {
        let files = vec!["prod.env".to_string(), "staging.env".to_string()];
        assert_eq!(
            filter_files(&files, "STAGING"),
            vec![&"staging.env".to_string()]
        );
    }

    #[test]
    fn selected_follows_filter_and_selection() {
        let mut app = App::new(vec!["alpha".into(), "beta".into(), "gamma".into()]);
        app.nav.query = "a".into();
        app.nav.selection = 1;
        assert_eq!(app.selected().as_deref(), Some("beta"));
        app.nav.query = "zzz".into();
        assert_eq!(app.selected(), None);
    }

    #[test]
    fn plain_action_table() {
        use PlainAct::*;
        assert_eq!(plain_action(false, false, None), Hint);
        assert_eq!(plain_action(false, true, Some(true)), Hint);
        assert_eq!(plain_action(true, false, None), AskAll);
        assert_eq!(plain_action(true, true, None), AskOne);
        assert_eq!(plain_action(true, false, Some(true)), Migrate);
        assert_eq!(plain_action(true, true, Some(true)), Migrate);
        assert_eq!(plain_action(true, false, Some(false)), SourcePlain);
        assert_eq!(plain_action(true, true, Some(false)), SourcePlain);
    }

    #[test]
    fn row_suffix_tags_plain() {
        assert_eq!(row_suffix(Kind::Plain), "plain");
        assert_eq!(row_suffix(Kind::Age), "");
    }

    fn key(c: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(c, m)
    }

    #[test]
    fn key_action_table() {
        let ctrl = |c| key(KeyCode::Char(c), KeyModifiers::CONTROL);
        let plain = |c| key(KeyCode::Char(c), KeyModifiers::NONE);
        let list = Mode::List;
        let age = Some(Kind::Age);
        assert_eq!(key_action(&list, &ctrl('n'), None, false), Act::New);
        assert_eq!(key_action(&list, &ctrl('e'), age, false), Act::Edit);
        assert_eq!(
            key_action(&list, &ctrl('d'), age, false),
            Act::ConfirmDelete
        );
        assert_eq!(key_action(&list, &ctrl('d'), None, false), Act::None);
        let from_preview = key_action(&Mode::Preview(vec![]), &ctrl('d'), age, true);
        assert_eq!(from_preview, Act::ConfirmDelete);
        let confirm = Mode::Confirm("a".into());
        assert_eq!(key_action(&confirm, &plain('y'), age, false), Act::Delete);
        assert_eq!(key_action(&confirm, &plain('n'), age, false), Act::Back);
        assert_eq!(
            key_action(
                &confirm,
                &key(KeyCode::Enter, KeyModifiers::NONE),
                age,
                false
            ),
            Act::Back
        );
        let prev = Mode::Preview(vec![]);
        assert_eq!(key_action(&prev, &plain('v'), age, true), Act::ToggleReveal);
        let right = key(KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(key_action(&list, &right, age, false), Act::NeedUnlock);
        assert_eq!(key_action(&list, &right, age, true), Act::Preview);
        assert_eq!(
            key_action(&list, &right, Some(Kind::Plain), false),
            Act::Preview
        );
        assert_eq!(key_action(&list, &right, None, true), Act::None);
    }

    /// Test key: bytes `[7; 32]` (same as `tests/it/common.rs`).
    const TEST_KEY: &str = "EEK1A4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DUXMDP";

    fn test_ctx(dir: &Path) -> Ctx {
        let paths = Paths {
            store: dir.join("store"),
            data: dir.join("data"),
        };
        store::ensure_store_mode(&paths.store).unwrap();
        let cfg = Config::load(&paths.store).unwrap();
        Ctx {
            paths,
            cfg,
            entries: vec![],
            wrap: Wrap::V2,
        }
    }

    /// The real unlock chain with only an env source over `env`.
    fn env_unlock(env: Option<&'static str>) -> impl Fn(&Ctx) -> Result<Vec<MasterKey>, EeError> {
        move |ctx: &Ctx| {
            let src = unlock::EnvSource::new(move |k| {
                (k == "MAGIC_EE_KEY")
                    .then(|| env.map(str::to_string))
                    .flatten()
            });
            unlock::unlock(&[&src], &unlock::NoCache, ctx.cfg.keyid.as_deref(), 0)
                .map_err(unlock_error)
        }
    }

    #[test]
    fn secret_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ctx = test_ctx(tmp.path());
        let keys = env_unlock(Some(TEST_KEY));
        write_secret_in(&mut ctx, "drive-a", b"password=00\n", &keys).unwrap();
        let file = ctx.paths.store.join("drive-a.age");
        let raw = fs::read(&file).unwrap();
        assert!(!raw.windows(11).any(|w| w == b"password=00"));
        ctx.reload();
        assert_eq!(ctx.entry("drive-a").map(|e| e.kind), Some(Kind::Age));
        let back = read_secret_in(&ctx, "drive-a", &keys).unwrap();
        assert_eq!(&back[..], b"password=00\n");
        // like `ee new`: never overwrites
        let e = write_secret_in(&mut ctx, "drive-a", b"x", &keys).unwrap_err();
        assert_eq!(e.code, Exit::Error);
        assert!(e.msg.contains("already exists"), "{}", e.msg);
        assert_eq!(
            &read_secret_in(&ctx, "drive-a", &keys).unwrap()[..],
            b"password=00\n"
        );
        // only on request, and only with the right key
        assert!(replace_secret_in(&ctx, "drive-a", b"y", &env_unlock(None)).is_err());
        replace_secret_in(&ctx, "drive-a", b"y", &keys).unwrap();
        assert_eq!(&read_secret_in(&ctx, "drive-a", &keys).unwrap()[..], b"y");
    }

    #[test]
    fn secret_locked_is_exit_3() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ctx = test_ctx(tmp.path());
        let e = write_secret_in(&mut ctx, "drive-a", b"x", &env_unlock(None)).unwrap_err();
        assert_eq!((e.code, e.code.code()), (Exit::Locked, 3));
        assert!(!ctx.paths.store.join("drive-a.age").exists());
        write_secret_in(&mut ctx, "drive-a", b"x", &env_unlock(Some(TEST_KEY))).unwrap();
        ctx.reload();
        let e = read_secret_in(&ctx, "drive-a", &env_unlock(None)).unwrap_err();
        assert_eq!(e.code.code(), 3);
    }

    #[test]
    fn secret_missing_plain_and_bad_name() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ctx = test_ctx(tmp.path());
        let keys = env_unlock(Some(TEST_KEY));
        let e = read_secret_in(&ctx, "drive-none", &keys).unwrap_err();
        assert_eq!(e.code, Exit::Error);
        fs::write(ctx.paths.store.join("drive-p"), "x=1\n").unwrap();
        ctx.reload();
        let e = read_secret_in(&ctx, "drive-p", &keys).unwrap_err();
        assert!(e.msg.contains("not encrypted"), "{}", e.msg);
        for bad in ["", ".x", "a/b", "ls"] {
            let e = write_secret_in(&mut ctx, bad, b"x", &keys).unwrap_err();
            assert_eq!(e.code, Exit::Usage, "{bad:?}");
        }
    }
}
