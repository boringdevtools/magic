//! Read-eval loop and interactive wiring (T9): prompt state + git worker per generation, completer with
//! PATH rescans, atuin, stats, OSC 7 and title.
use crate::atuin::{self, Atuin};
use crate::complete::{Candidates, Complete, Completer};
use crate::config::Config;
use crate::editor::{self, LineReader, Msg, Read};
use crate::exec::Shell;
use crate::history::History;
use crate::prompt::{self, PromptState, PromptText, ctx, git};
use crate::{expand, parse, stats, term};
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

const BUILTINS: &[&str] = &[
    "cd", "exit", "export", "unset", "alias", "source", "jobs", "fg", "bg", "ee", "eee",
];

/// Completer plus the newest PATH scan (arrives as `Msg::Commands` while the editor reads).
struct Comp {
    inner: Completer,
    cmds: Rc<RefCell<Option<Arc<Vec<String>>>>>,
}

impl Complete for Comp {
    fn complete(&mut self, text: &str, cursor: usize) -> Candidates {
        if let Some(c) = self.cmds.borrow_mut().take() {
            self.inner.path_cmds = c;
        }
        self.inner.complete(text, cursor)
    }
}

/// Interactive-only state.
struct Ui {
    cfg: Config,
    st: Rc<RefCell<PromptState>>,
    tx: Sender<Msg>,
    git: Option<Sender<git::Request>>,
    k8s: ctx::K8sCache,
    node: ctx::NodeCache,
    atuin: Option<Atuin>,
    scanned: Option<String>,
    osc_cwd: String,
}

fn scan(tx: &Sender<Msg>, path: &str) {
    let (tx, dirs) = (tx.clone(), std::env::split_paths(path).collect::<Vec<_>>());
    std::thread::spawn(move || {
        let _ = tx.send(Msg::Commands(Arc::new(
            crate::complete::sources::scan_path(&dirs),
        )));
    });
}

fn has(cfg: &Config, part: &str) -> bool {
    cfg.prompt.parts.iter().any(|p| p == part)
}

fn tty_write(s: &str) {
    let mut e = std::io::stderr();
    let _ = e.write_all(s.as_bytes()).and_then(|_| e.flush());
}

impl Ui {
    /// Before each main prompt: gather sync prompt parts, ask the git worker, terminal sequences,
    /// completer names, PATH rescan.
    fn before_prompt(&mut self, sh: &mut Shell, generation: u64, co: &mut Comp) -> Duration {
        let v = &sh.vars;
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let home = v.get("HOME").cloned().unwrap_or_default();
        let mut wait = Duration::ZERO;
        {
            let mut st = self.st.borrow_mut();
            st.cwd = cwd.to_string_lossy().into_owned();
            st.home = home.clone();
            st.status = sh.status;
            st.counts = None;
            st.branch = has(&self.cfg, "git").then(|| git::branch(&cwd)).flatten();
            if st.branch.is_some() {
                let (tx, ms) = (&self.tx, self.cfg.prompt.git_timeout_ms);
                let w = self
                    .git
                    .get_or_insert_with(|| git::spawn_worker("git", ms, tx.clone()));
                let cwd = cwd.clone();
                if w.send(git::Request { generation, cwd }).is_ok() {
                    wait = Duration::from_millis(ms);
                }
            }
            let fs = ctx::RealFs;
            st.node = has(&self.cfg, "node")
                .then(|| self.node.get(&cwd, &fs))
                .flatten();
            st.k8s = has(&self.cfg, "k8s")
                .then(|| {
                    let def = Path::new(&home).join(".kube/config");
                    self.k8s
                        .get(v.get("KUBECONFIG").map(String::as_str), &def, &fs)
                })
                .flatten();
            st.gcloud = has(&self.cfg, "gcloud")
                .then(|| {
                    let dir = v
                        .get("CLOUDSDK_CONFIG")
                        .map_or_else(|| Path::new(&home).join(".config/gcloud"), PathBuf::from);
                    let active = v.get("CLOUDSDK_ACTIVE_CONFIG_NAME").map(String::as_str);
                    ctx::gcloud_project(&dir, active, &fs)
                })
                .flatten();
            st.user = v.get("USER").cloned().unwrap_or_default();
            st.ssh = v.contains_key("SSH_CONNECTION");
        }
        if self.cfg.term.osc7 && self.osc_cwd != self.st.borrow().cwd {
            self.osc_cwd = self.st.borrow().cwd.clone();
            tty_write(&term::osc7(&self.st.borrow().host, &self.osc_cwd));
        }
        if self.cfg.term.title {
            tty_write(&term::title(&format!(
                "msh: {}",
                prompt::dir_text(&self.st.borrow().cwd, &home, 0)
            )));
        }
        let mut names: Vec<String> = sh.aliases.keys().chain(sh.fns.keys()).cloned().collect();
        names.extend(BUILTINS.iter().map(|s| s.to_string()));
        co.inner.names = names;
        let path = sh.vars.get("PATH").cloned().unwrap_or_default();
        if self.scanned.as_ref() != Some(&path) {
            scan(&self.tx, &path);
            self.scanned = Some(path);
        }
        if let Some(id) = self.atuin.as_ref().and_then(Atuin::session) {
            sh.vars.entry("ATUIN_SESSION".into()).or_insert(id);
        }
        wait
    }
}

fn plain(p: &str) -> PromptText {
    PromptText {
        lines: vec![p.to_string()],
        width_last: editor::render::visible_width(p),
    }
}

/// Stats bucket for one line (aliases applied as `run_text` does); `None` for empty/invalid lines.
fn classify(sh: &Shell, text: &str) -> Option<Option<&'static str>> {
    match parse::parse_line(&expand::alias_text(text, &sh.aliases)) {
        Ok(crate::ast::Line::Native(_)) => Some(None),
        Ok(crate::ast::Line::Fallback { reason, .. }) => Some(Some(stats::reason_name(&reason))),
        _ => None,
    }
}

/// Read-eval loop. Lines are joined while `parse::incomplete` (D7). `cfg` = interactive (editor) mode.
/// Returns the exit status.
pub fn repl(sh: &mut Shell, rd: &mut dyn LineReader, hist: &History, cfg: Option<Config>) -> i32 {
    let (tx, rx) = channel();
    let cmds = Rc::new(RefCell::new(None));
    let mut co = Comp {
        inner: Completer::new(cfg.as_ref().map(|c| c.complete.clone()).unwrap_or_default()),
        cmds: cmds.clone(),
    };
    let mut ui = cfg.map(|cfg| {
        let no_atuin = sh.vars.get("MSH_NO_ATUIN").is_some_and(|v| v == "1");
        let path = sh.vars.get("PATH").cloned().unwrap_or_default();
        let atuin = atuin::find(&cfg.history.atuin, no_atuin, &path)
            .map(|p| Atuin::start(p, sh.vars.clone().into_iter().collect()));
        let st = PromptState {
            host: nix::unistd::gethostname()
                .map(|h| h.to_string_lossy().into_owned())
                .unwrap_or_default(),
            ..Default::default()
        };
        Ui {
            cfg,
            st: Rc::new(RefCell::new(st)),
            tx: tx.clone(),
            git: None,
            k8s: Default::default(),
            node: Default::default(),
            atuin,
            scanned: None,
            osc_cwd: String::new(),
        }
    });
    if let Some(u) = &ui {
        let (st, cmds) = (u.st.clone(), cmds.clone());
        rd.set_on_msg(Box::new(move |m| match m {
            Msg::Git { counts, .. } => {
                st.borrow_mut().counts = Some(counts);
                true
            }
            Msg::Commands(c) => {
                *cmds.borrow_mut() = Some(c);
                false
            }
        }));
    }
    let stats_path = stats::path(&sh.vars);
    let mut counts = stats::Counts::default();
    let mut generation = 0;
    let mut buf = String::new();
    loop {
        if sh.jobs.hup.load(Ordering::Relaxed) {
            break;
        }
        if buf.is_empty() {
            sh.jobs.reap();
        }
        generation += 1;
        let cont = !buf.is_empty();
        let wait = match ui.as_mut() {
            Some(u) if !cont => u.before_prompt(sh, generation, &mut co),
            _ => Duration::ZERO,
        };
        rd.set_git_wait(wait);
        let r = {
            let st = ui.as_ref().map(|u| (u.st.clone(), &u.cfg.prompt));
            let prompt = |w: u16| match (&st, cont) {
                (None, _) => plain(""),
                (Some(_), true) => plain("> "),
                (Some((st, cfg)), false) => prompt::render(&st.borrow(), cfg, w),
            };
            let vars = &sh.vars;
            let at = ui.as_ref().and_then(|u| u.atuin.as_ref());
            let mut f = |q: &str| at.and_then(|a| a.search(q, vars.iter()));
            rd.read_line(&mut editor::ReadCx {
                prompt: &prompt,
                history: hist,
                complete: &mut co,
                rx: &rx,
                generation,
                search: at.map(|_| &mut f as &mut editor::SearchFn<'_>),
            })
        };
        match r {
            Ok(Read::Line(l)) => buf.push_str(&l),
            Ok(Read::Interrupted) => {
                buf.clear();
                continue;
            }
            Ok(Read::Eof) if rd.exit_at_prompt() => break,
            Ok(Read::Eof) | Err(_) => {
                if !buf.is_empty() {
                    let text = std::mem::take(&mut buf);
                    run_line(sh, ui.as_mut(), &mut counts, text.trim_end_matches('\n'));
                    if sh.exit.is_some() {
                        break;
                    }
                }
                if ui.is_none() || sh.jobs.may_exit() {
                    break;
                }
                continue;
            }
        }
        if parse::incomplete(&buf) {
            continue;
        }
        let text = std::mem::take(&mut buf);
        if text.split_whitespace().next() != Some("exit") {
            sh.jobs.warned = false; // D10: warn again after any other command
        }
        let text = text.trim_end_matches('\n');
        hist.add(text);
        run_line(sh, ui.as_mut(), &mut counts, text);
        if counts.lines >= 20 {
            let _ = stats::flush(&stats_path, &std::mem::take(&mut counts));
        }
        if sh.exit.is_some() {
            break;
        }
    }
    let _ = stats::flush(&stats_path, &counts);
    if let Some(a) = ui.and_then(|u| u.atuin) {
        a.finish(Duration::from_millis(200));
    }
    sh.jobs.hangup_all();
    sh.exit.unwrap_or(sh.status)
}

/// Run one complete line: stats, title, atuin start/end, duration for the prompt.
fn run_line(sh: &mut Shell, ui: Option<&mut Ui>, counts: &mut stats::Counts, text: &str) {
    if let Some(c) = classify(sh, text) {
        counts.record(c);
    }
    let Some(u) = ui.filter(|_| !text.trim().is_empty() && !text.starts_with(' ')) else {
        sh.run_text(text);
        return;
    };
    if u.cfg.term.title
        && let Some(w) = text.split_whitespace().next()
    {
        tty_write(&term::title(w));
    }
    if let Some(a) = &u.atuin {
        a.begin(text);
    }
    let t0 = Instant::now();
    let st = sh.run_text(text);
    let d = t0.elapsed();
    if let Some(a) = &u.atuin {
        a.end(st, d);
    }
    u.st.borrow_mut().duration_ms = d.as_millis() as u64;
}
