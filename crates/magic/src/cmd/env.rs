//! `magic env` (ee): pick or name a file in `~/.config/envvars` and print shell
//! code on stdout for the v2 shell wrapper to eval. Encrypted files (`<name>.age`)
//! are decrypted in memory and printed; plain files get a `source '<path>'` line
//! plus a warning. Everything else goes to stderr; the TUI draws on /dev/tty.

mod cli;
mod crypt;
pub(crate) mod diag;
mod edit;
mod emit;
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
use std::rc::Rc;
use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::KeyCode;
use ratatui::text::Line;
use zeroize::Zeroizing;

use crate::tui::util::{
    filter_by_substring, increment_count, load_counts, load_history, mru_order, record_usage,
    sh_quote, usage_entries,
};
use crate::tui::{
    ListNav, Screen, Tty, body_height, is_ctrl, read_key, report_screen, row_line, scroll_key,
    tty_message,
};
use cli::{Command, FromSrc, KeyCmd};
use emit::{EeError, Exit, Wrap};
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

fn load_file_lines(path: &Path) -> Vec<String> {
    match fs::File::open(path) {
        Ok(f) => BufReader::new(f)
            .lines()
            .map(|l| l.unwrap_or_else(|e| format!("(error reading line: {e})")))
            .collect(),
        Err(e) => vec![format!("(error reading file: {e})")],
    }
}

enum Mode {
    List,
    /// Lines of the previewed file; `Rc` keeps per-frame clones O(1).
    Preview(Rc<Vec<String>>),
    Report,
}

struct App {
    files: Vec<String>,
    /// Names of plain (unencrypted) rows.
    plain: HashSet<String>,
    nav: ListNav,
    mode: Mode,
    preview_scroll: usize,
    report_scroll: usize,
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

    fn selected_is_plain(&self) -> bool {
        self.selected().is_some_and(|n| self.plain.contains(&n))
    }
}

/// The picker. Plain rows can be previewed and edited; encrypted rows are only
/// chosen (their preview and editing arrive with the key-aware modes).
fn pick(dir: &Path, files: Vec<String>, plain: HashSet<String>) -> io::Result<Option<String>> {
    let cnt_path = dir.join(COUNTS_FILE);
    let mut tty = Tty::open()?;
    let mut app = App::new(files);
    app.plain = plain;

    loop {
        let (w, h) = tty.size()?;
        let pal = tty.pal;
        let screen = match &app.mode {
            Mode::List => {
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
                        let suffix = if app.plain.contains(*n) { "plain" } else { "" };
                        row_line(&pal, n, suffix, i == app.nav.selection)
                    })
                    .collect();
                Screen {
                    header: app.nav.header(&pal),
                    rows,
                    footer: "  ↑↓ navigate  → preview (plain)  enter source  ^e edit (plain)  ^r report  esc quit"
                        .into(),
                    cursor: Some(app.nav.cursor_col()),
                }
            }
            Mode::Preview(lines) => {
                let max = (w as usize).saturating_sub(4);
                let rows = lines
                    .iter()
                    .skip(app.preview_scroll)
                    .take(body_height(h))
                    .map(|l| Line::raw(format!("  {}", l.chars().take(max).collect::<String>())))
                    .collect();
                Screen {
                    header: Line::styled(
                        format!("  {}", app.selected().unwrap_or_default()),
                        pal.bold,
                    ),
                    rows,
                    footer: "  ← esc back  ↑↓ scroll  enter source  ^e edit  ^r report".into(),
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
        match &app.mode {
            Mode::Report => match k.code {
                KeyCode::Esc | KeyCode::Left => app.mode = Mode::List,
                _ => {
                    let total = app.files.len();
                    scroll_key(&k, &mut app.report_scroll, total, h);
                }
            },
            Mode::Preview(lines) => {
                let total = lines.len();
                match k.code {
                    KeyCode::Esc | KeyCode::Left => app.mode = Mode::List,
                    KeyCode::Enter => {
                        if let Some(name) = app.selected() {
                            return Ok(Some(name));
                        }
                    }
                    KeyCode::Up | KeyCode::Down => {
                        scroll_key(&k, &mut app.preview_scroll, total, h)
                    }
                    _ if is_ctrl(&k, 'e') => {
                        if let Some(name) = app.selected() {
                            let path = dir.join(&name);
                            edit(&mut tty, &path)?;
                            app.mode = Mode::Preview(Rc::new(load_file_lines(&path)));
                        }
                    }
                    _ if is_ctrl(&k, 'r') => {
                        app.mode = Mode::Report;
                        app.report_scroll = 0;
                    }
                    _ => {}
                }
            }
            Mode::List => match k.code {
                KeyCode::Esc => return Ok(None),
                KeyCode::Enter => {
                    if let Some(name) = app.selected() {
                        return Ok(Some(name));
                    }
                }
                KeyCode::Right => {
                    if app.selected_is_plain()
                        && let Some(name) = app.selected()
                    {
                        app.mode = Mode::Preview(Rc::new(load_file_lines(&dir.join(name))));
                        app.preview_scroll = 0;
                    }
                }
                _ if is_ctrl(&k, 'e') => {
                    if app.selected_is_plain()
                        && let Some(name) = app.selected()
                    {
                        edit(&mut tty, &dir.join(name))?;
                    }
                }
                _ if is_ctrl(&k, 'r') => {
                    app.mode = Mode::Report;
                    app.report_scroll = 0;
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

fn edit(tty: &mut Tty, path: &Path) -> io::Result<()> {
    tty.suspend()?;
    let r = crate::tui::util::edit_file(path);
    tty.resume()?;
    r
}

fn source_line(path: &Path) -> String {
    format!("source {}", sh_quote(&path.to_string_lossy()))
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
    .map_err(|e| {
        let code = match e {
            unlock::UnlockError::Locked { .. } => Exit::Locked,
            unlock::UnlockError::Stopped { .. } => Exit::Error,
        };
        EeError::new(code, e.to_string())
    })
}

/// Decrypts the stored file of `name` with the unlocked keys.
fn open_entry(ctx: &Ctx, name: &str, prompt: &dyn Prompt) -> Result<Zeroizing<Vec<u8>>, EeError> {
    let bytes = fs::read(ctx.paths.store.join(format!("{name}.age"))).map_err(err_io)?;
    let keys = unlock_keys(ctx, prompt)?;
    match crypt::open(name, &bytes, &keys) {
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
    let keys = unlock_keys(ctx, prompt)?;
    let _lock = store::lock(&ctx.paths.store, name)
        .map_err(|e| EeError::new(Exit::Error, format!("{name}: {e}")))?;
    let file = format!("{name}.age");
    if ctx.paths.store.join(&file).exists() {
        return Err(EeError::new(Exit::Error, format!("{name} already exists")));
    }
    let sealed = crypt::seal(name, &content, &keys[0])?;
    store::atomic_write(&ctx.paths.store, &file, &sealed, FailPoint::None).map_err(err_io)?;
    record_key_id(ctx, &keys[0]);
    eprintln!("created {name}");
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

fn pick_and_source(ctx: &mut Ctx, prompt: &dyn Prompt) -> Result<(), EeError> {
    if ctx.entries.is_empty() {
        eprintln!("No env files in ~/.config/envvars");
        std::process::exit(1);
    }
    let dir = ctx.paths.store.clone();
    let names: Vec<String> = ctx.entries.iter().map(|e| e.name.clone()).collect();
    let files = mru_order(&names, &load_history(&dir.join(HISTORY_FILE)));
    let plain = ctx
        .entries
        .iter()
        .filter(|e| e.kind == Kind::Plain)
        .map(|e| e.name.clone())
        .collect();
    if let Some(name) = pick(&dir, files, plain).map_err(err_io)? {
        source_name(ctx, &name, prompt, true)?;
    }
    Ok(())
}

fn not_implemented() -> EeError {
    EeError::new(Exit::Usage, "not implemented")
}

fn dispatch(cmd: Command) -> Result<Exit, EeError> {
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
    let mut ctx = Ctx {
        paths,
        cfg,
        entries,
        wrap,
    };
    let prompt = TtyPrompt;
    let interactive = interactive();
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
            pick_and_source(&mut ctx, &prompt)?;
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
        Command::Edit(name) => edit::run_edit(&mut ctx, name.as_deref())?,
        Command::Rm(name) => manage::run_rm(&mut ctx, &name)?,
        Command::Mv(a, b) => manage::run_mv(&mut ctx, &a, &b)?,
        Command::Ls => return Ok(list(&ctx)),
        Command::Show { .. } => return Err(not_implemented()),
        Command::Decrypt(name) => decrypt(&ctx, &name, &prompt)?,
        Command::Exec { names, cmd } => exec::run(&ctx, &names, &cmd)?,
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
        Command::Sync { dry_run } => sync::run(&ctx, dry_run)?,
        #[cfg(not(feature = "onepassword"))]
        Command::Sync { .. } => {
            return Err(EeError::new(
                Exit::Error,
                "ee sync needs a build with the onepassword feature",
            ));
        }
    }
    Ok(Exit::Ok)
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
}
