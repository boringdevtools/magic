//! Redirects, pipelines in process groups, fn calls, fallback child, `$(...)` capture (T5).
use crate::ast::{AndOr, Command, Line, List, Op, Pipeline, Redirect, Sep, Word};
use crate::config::{FnDef, Vars};
use crate::expand::{self, Subst};
use crate::jobs::Jobs;
use nix::unistd::Pid;
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::process::Stdio;

pub struct Shell {
    /// D1: one variable space, passed to every child as its environment.
    pub vars: BTreeMap<String, String>,
    /// `$0`, `$1`… (`$0` = `msh` or the `-c` name).
    pub args: Vec<String>,
    pub status: i32,
    pub aliases: BTreeMap<String, String>,
    pub fns: BTreeMap<String, FnDef>,
    pub fallback: String,
    pub jobs: Jobs,
    /// Set by `exit`: the shell ends with this status after the current line.
    pub exit: Option<i32>,
    /// Stdout of `$(…)` (and ee/eee) while it runs.
    capture: Option<OwnedFd>,
    /// `ee … < file`: stdin file for the `magic` child of ee/eee (consumed by `run_captured`).
    pub(crate) pending_in: Option<String>,
    pub(crate) source_depth: u8,
    fn_depth: u8,
}

/// An expanded redirect.
enum Rd {
    Out(String, bool), // append
    In(String),
    Err(String, bool),
    ErrToOut,
}

/// One pipeline stage after expansion.
struct Stage {
    argv: Vec<String>,
    env: Vec<(String, String)>,
    redirs: Vec<Rd>,
}

pub fn err(msg: impl std::fmt::Display) {
    eprintln!("msh: {msg}");
}

/// Builtin names (`builtins::run` handles them).
pub fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "cd" | "exit"
            | "export"
            | "unset"
            | "alias"
            | "source"
            | "."
            | "jobs"
            | "fg"
            | "bg"
            | "ee"
            | "eee"
    )
}

/// A redirect target in the parent: `None` = inherit.
type Fd = Option<OwnedFd>;

fn open(path: &str, out: bool, append: bool) -> Result<OwnedFd, String> {
    let r = if out {
        OpenOptions::new()
            .write(true)
            .create(true)
            .append(append)
            .truncate(!append)
            .open(path)
    } else {
        File::open(path)
    };
    r.map(OwnedFd::from)
        .map_err(|e| format!("{path}: {}", io_msg(&e)))
}

fn io_msg(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => "no such file or directory".into(),
        io::ErrorKind::PermissionDenied => "permission denied".into(),
        _ => e.to_string(),
    }
}

fn dup(fd: impl AsFd) -> Fd {
    fd.as_fd().try_clone_to_owned().ok()
}

/// Apply redirects in order to (stdin, stdout, stderr).
fn redirect(rds: &[Rd], mut io: (Fd, Fd, Fd)) -> Result<(Fd, Fd, Fd), String> {
    for r in rds {
        match r {
            Rd::Out(p, a) => io.1 = Some(open(p, true, *a)?),
            Rd::Err(p, a) => io.2 = Some(open(p, true, *a)?),
            Rd::In(p) => io.0 = Some(open(p, false, false)?),
            Rd::ErrToOut => {
                io.2 = match &io.1 {
                    Some(fd) => dup(fd),
                    None => dup(io::stdout()),
                }
            }
        }
    }
    Ok(io)
}

fn stdio(fd: Fd) -> Stdio {
    fd.map_or_else(Stdio::inherit, Stdio::from)
}

/// `$(…)`: runs the list with stdout captured.
struct Cap<'a>(&'a mut Shell);

impl Subst for Cap<'_> {
    fn run(&mut self, list: &List) -> Result<String, expand::Error> {
        let (mut r, w) = io::pipe().map_err(|e| expand::Error(e.to_string()))?;
        let reader = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            b
        });
        // a subshell in sh: state changes inside `$(…)` do not reach the shell
        let sh = &mut *self.0;
        let state = (
            sh.vars.clone(),
            sh.aliases.clone(),
            sh.exit.take(),
            std::env::current_dir(),
        );
        let saved = sh.capture.replace(w.into());
        let st = sh.run_list(list);
        sh.capture = saved;
        (sh.vars, sh.aliases, sh.exit) = (state.0, state.1, state.2);
        if let Ok(d) = state.3 {
            let _ = std::env::set_current_dir(d);
        }
        let out = reader.join().unwrap_or_default();
        sh.status = st;
        let mut s = String::from_utf8_lossy(&out).into_owned();
        s.truncate(s.trim_end_matches('\n').len());
        Ok(s)
    }
}

impl Shell {
    pub fn new(interactive: bool, args: Vec<String>) -> Shell {
        let mut vars: BTreeMap<String, String> = std::env::vars().collect();
        let lvl = vars
            .get("SHLVL")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        vars.insert("SHLVL".into(), (lvl + 1).to_string());
        vars.insert("MAGIC_INIT_V".into(), "2".into());
        vars.insert("MSH_VERSION".into(), env!("CARGO_PKG_VERSION").into());
        if let Ok(d) = std::env::current_dir() {
            vars.insert("PWD".into(), d.to_string_lossy().into_owned());
        }
        Shell {
            vars,
            args,
            status: 0,
            aliases: BTreeMap::new(),
            fns: BTreeMap::new(),
            fallback: "sh".into(),
            jobs: Jobs::new(interactive),
            exit: None,
            capture: None,
            pending_in: None,
            source_depth: 0,
            fn_depth: 0,
        }
    }

    /// Variables for expansion: the environment plus `?`, `$`, `#`, `0`…`9` (`config::Vars` keys).
    pub fn expand_vars(&self) -> Vars {
        let mut v = Vars(self.vars.clone());
        let (a0, rest) = self
            .args
            .split_first()
            .map_or(("msh", &[][..]), |(a, r)| (a.as_str(), r));
        v.set_params(a0, rest);
        v.set_status(self.status);
        v.set("$", &std::process::id().to_string());
        v
    }

    fn words(&mut self, ws: &[Word]) -> Result<Vec<String>, String> {
        let v = self.expand_vars();
        expand::words(ws, &v, &mut Cap(self)).map_err(|e| e.0)
    }

    fn word(&mut self, w: &Word) -> Result<String, String> {
        Ok(self.words(std::slice::from_ref(w))?.join(" "))
    }

    /// Writer for builtin stdout: the `$(…)` capture or the shell's stdout.
    pub fn out(&self) -> Box<dyn Write> {
        match self.capture.as_ref().and_then(dup) {
            Some(w) => Box::new(File::from(w)),
            None => Box::new(io::stdout()),
        }
    }

    /// Run one complete line of text: aliases (D4), parse, native or fallback. Returns its status.
    pub fn run_text(&mut self, text: &str) -> i32 {
        let text = expand::alias_text(text, &self.aliases).into_owned();
        let st = match crate::parse::parse_line(&text) {
            Ok(Line::Empty) => self.status,
            Ok(Line::Native(list)) => self.run_list(&list),
            Ok(Line::Fallback { text, .. }) => self.run_fallback(&text),
            Err(e) => {
                err(format_args!("parse error at {}: {}", e.pos + 1, e.msg));
                2
            }
        };
        self.status = st;
        st
    }

    fn run_fallback(&mut self, text: &str) -> i32 {
        let first = text.split_whitespace().next().unwrap_or("");
        if matches!(first, "cd" | "export" | "unset" | "source" | ".") {
            err("note: env changes in an sh line are lost");
        }
        if io::stderr().is_terminal() {
            eprintln!("\x1b[2msh:\x1b[0m");
        }
        let mut argv = vec![self.fallback.clone(), "-c".into(), text.to_string()];
        argv.extend(self.args.iter().cloned());
        let st = Stage {
            argv,
            env: vec![],
            redirs: vec![],
        };
        let control = self.jobs.control && self.capture.is_none();
        self.spawn(vec![st], text, false, control)
    }

    pub fn run_list(&mut self, list: &List) -> i32 {
        let mut st = self.status;
        for (ao, sep) in &list.0 {
            st = match sep {
                Sep::Bg => self.run_bg(ao),
                Sep::Seq => self.run_andor(ao),
            };
            self.status = st;
            if self.exit.is_some() {
                break;
            }
        }
        st
    }

    fn run_andor(&mut self, ao: &AndOr) -> i32 {
        let mut st = self.run_pipeline(&ao.first);
        for (op, p) in &ao.rest {
            if self.exit.is_some() {
                break;
            }
            self.status = st;
            if matches!((op, st == 0), (Op::And, true) | (Op::Or, false)) {
                st = self.run_pipeline(p);
            }
        }
        st
    }

    /// `a && b &`: only a single pipeline is a job in v1; an and-or list goes to the fallback.
    fn run_bg(&mut self, ao: &AndOr) -> i32 {
        if !ao.rest.is_empty() {
            err("background and-or lists are not supported in v1");
            return 2;
        }
        match self.stages(&ao.first) {
            Ok(stages) => {
                let text = stages
                    .iter()
                    .map(|s| s.argv.join(" "))
                    .collect::<Vec<_>>()
                    .join(" | ");
                let control = self.jobs.control && self.capture.is_none();
                self.spawn(stages, &text, true, control)
            }
            Err((msg, st)) => {
                err(msg);
                st
            }
        }
    }

    fn run_pipeline(&mut self, p: &Pipeline) -> i32 {
        if let [cmd] = p.0.as_slice() {
            return self.run_simple(cmd);
        }
        match self.stages(p) {
            Ok(stages) => {
                let text = stages
                    .iter()
                    .map(|s| s.argv.join(" "))
                    .collect::<Vec<_>>()
                    .join(" | ");
                self.spawn(
                    stages,
                    &text,
                    false,
                    self.jobs.control && self.capture.is_none(),
                )
            }
            Err((msg, st)) => {
                err(msg);
                st
            }
        }
    }

    fn assigns(&mut self, cmd: &Command) -> Result<Vec<(String, String)>, String> {
        let mut out = Vec::new();
        for (k, w) in &cmd.assigns {
            out.push((k.clone(), self.word(w)?));
        }
        Ok(out)
    }

    fn redirs(&mut self, cmd: &Command) -> Result<Vec<Rd>, String> {
        let mut out = Vec::new();
        for r in &cmd.redirs {
            out.push(match r {
                Redirect::Out(w) => Rd::Out(self.word(w)?, false),
                Redirect::Append(w) => Rd::Out(self.word(w)?, true),
                Redirect::In(w) => Rd::In(self.word(w)?),
                Redirect::Err(w) => Rd::Err(self.word(w)?, false),
                Redirect::ErrAppend(w) => Rd::Err(self.word(w)?, true),
                Redirect::ErrToOut => Rd::ErrToOut,
            });
        }
        Ok(out)
    }

    /// One command not in a pipeline: assignments only, builtin, fn or external.
    fn run_simple(&mut self, cmd: &Command) -> i32 {
        let r = (|| {
            let argv = self.words(&cmd.words)?;
            let env = self.assigns(cmd)?;
            let redirs = self.redirs(cmd)?;
            Ok::<_, String>((argv, env, redirs))
        })();
        let (argv, env, redirs) = match r {
            Ok(x) => x,
            Err(e) => {
                err(e);
                return 1;
            }
        };
        if argv.is_empty() {
            if let Err(e) = redirect(&redirs, (None, None, None)) {
                err(e);
                return 1;
            }
            self.vars.extend(env); // D1: `X=1` alone sets and exports
            return self.status;
        }
        let name = argv[0].clone();
        if is_builtin(&name) || self.fns.contains_key(&name) {
            // D1: `VAR=x builtin` applies for that call and is restored.
            // v1: builtins and native fns take only `>` / `>>`
            let wrap = matches!(name.as_str(), "ee" | "eee");
            if redirs
                .iter()
                .any(|r| !matches!(r, Rd::Out(..)) && !(wrap && matches!(r, Rd::In(_))))
                && !matches!(self.fns.get(&name), Some(FnDef::Sh { .. }))
            {
                err(format_args!("{name}: only > and >> redirects (v1)"));
                return 2;
            }
            let saved: Vec<_> = env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone(), self.vars.get(k).cloned()))
                .collect();
            self.vars.extend(env.iter().cloned());
            let st = match self.fns.get(&name).cloned() {
                Some(FnDef::Native(body)) => match redirect(&redirs, (None, None, None)) {
                    Ok((_, Some(out), _)) => {
                        let saved = self.capture.replace(out);
                        let st = self.call_fn(&argv, &body);
                        self.capture = saved;
                        st
                    }
                    Ok(_) => self.call_fn(&argv, &body),
                    Err(e) => {
                        err(e);
                        1
                    }
                },
                Some(FnDef::Sh { .. }) => self.run_stages(argv, env, redirs),
                None => match redirect(&redirs, (None, None, None)) {
                    Ok((_, out, _)) => {
                        self.pending_in = redirs.iter().rev().find_map(|r| match r {
                            Rd::In(p) if wrap => Some(p.clone()),
                            _ => None,
                        });
                        let mut w: Box<dyn Write> = match out {
                            Some(fd) => Box::new(File::from(fd)),
                            None => self.out(),
                        };
                        crate::builtins::run(self, &argv, &mut *w)
                    }
                    Err(e) => {
                        err(e);
                        1
                    }
                },
            };
            for (k, tmp, v) in saved {
                if self.vars.get(&k) != Some(&tmp) {
                    continue; // the builtin set it itself (`X=1 export X=2`, `PWD=/a cd /b`)
                }
                match v {
                    Some(v) => self.vars.insert(k, v),
                    None => self.vars.remove(&k),
                };
            }
            return st;
        }
        self.run_stages(argv, env, redirs)
    }

    fn run_stages(
        &mut self,
        argv: Vec<String>,
        env: Vec<(String, String)>,
        redirs: Vec<Rd>,
    ) -> i32 {
        let argv = self.sh_fn_argv(argv);
        let text = argv.join(" ");
        let control = self.jobs.control && self.capture.is_none();
        self.spawn(vec![Stage { argv, env, redirs }], &text, false, control)
    }

    /// `{ sh = … }` fn: `<fallback> -c '<script>' <name> "$@"` (C1).
    fn sh_fn_argv(&self, argv: Vec<String>) -> Vec<String> {
        match self.fns.get(&argv[0]) {
            Some(FnDef::Sh { sh: script }) => {
                let mut v = vec![self.fallback.clone(), "-c".into(), script.clone()];
                v.extend(argv);
                v
            }
            _ => argv,
        }
    }

    /// Native fn: run the body with `$0` = name, `$1`… = args; restored afterwards.
    fn call_fn(&mut self, argv: &[String], body: &str) -> i32 {
        if self.fn_depth >= 32 {
            err(format_args!("{}: fn calls nested too deep", argv[0]));
            return 2;
        }
        let saved = std::mem::replace(&mut self.args, argv.to_vec());
        self.fn_depth += 1;
        let st = self.run_text(body);
        self.fn_depth -= 1;
        self.args = saved;
        st
    }

    /// Expand every stage of a pipeline (D5: simple fn bodies are spliced in).
    fn stages(&mut self, p: &Pipeline) -> Result<Vec<Stage>, (String, i32)> {
        let mut out = Vec::new();
        for cmd in &p.0 {
            self.stage(cmd, &mut out, 0)?;
        }
        Ok(out)
    }

    fn stage(
        &mut self,
        cmd: &Command,
        out: &mut Vec<Stage>,
        depth: u8,
    ) -> Result<(), (String, i32)> {
        let e1 = |e: String| (e, 1);
        let argv = self.words(&cmd.words).map_err(e1)?;
        let env = self.assigns(cmd).map_err(e1)?;
        let redirs = self.redirs(cmd).map_err(e1)?;
        let name = argv.first().cloned().unwrap_or_default();
        let refuse = || (format!("{name}: not allowed in a pipeline (v1)"), 2);
        if is_builtin(&name) {
            return Err(refuse());
        }
        if let Some(FnDef::Native(body)) = self.fns.get(&name).cloned() {
            let body = expand::alias_text(&body, &self.aliases).into_owned();
            let pipe = match crate::parse::parse_line(&body) {
                Ok(Line::Native(List(v)))
                    if depth < 8 && v.len() == 1 && v[0].0.rest.is_empty() =>
                {
                    v.into_iter().next().map(|(ao, _)| ao.first)
                }
                _ => None,
            };
            let Some(pipe) = pipe else {
                return Err(refuse());
            };
            let saved = std::mem::replace(&mut self.args, argv);
            let r = pipe
                .0
                .iter()
                .try_for_each(|c| self.stage(c, out, depth + 1));
            self.args = saved;
            return r;
        }
        if argv.is_empty() {
            return Err(("empty command in a pipeline".into(), 2));
        }
        let argv = self.sh_fn_argv(argv);
        out.push(Stage { argv, env, redirs });
        Ok(())
    }

    /// Start the stages as one job (own process group when `control`), wait unless `bg`.
    fn spawn(&mut self, stages: Vec<Stage>, text: &str, bg: bool, control: bool) -> i32 {
        let n = stages.len();
        let (mut pgid, mut pids) = (None::<Pid>, Vec::new());
        let mut prev: Fd = None;
        let mut last_err = None;
        for (i, st) in stages.into_iter().enumerate() {
            let (next, w): (Fd, Fd) = if i + 1 < n {
                match io::pipe() {
                    Ok((r, w)) => (Some(r.into()), Some(w.into())),
                    Err(e) => {
                        err(format_args!("pipe: {e}"));
                        last_err = Some(1);
                        break;
                    }
                }
            } else {
                (None, None)
            };
            let out = w.or_else(|| self.capture.as_ref().and_then(dup));
            match self.spawn_one(&st, (prev.take(), out, None), pgid, control) {
                Ok(pid) => {
                    pgid.get_or_insert(pid);
                    pids.push(pid);
                    if i + 1 == n {
                        last_err = None;
                    }
                }
                Err(code) => last_err = Some(code),
            }
            prev = next; // our copies of the pipe ends drop here (D9)
        }
        let Some(pgid) = pgid else {
            return last_err.unwrap_or(1);
        };
        let pgid = if control {
            pgid
        } else {
            nix::unistd::getpgrp()
        };
        let idx = self.jobs.add(pgid, pids, text, bg, control);
        if bg {
            if self.jobs.control {
                let j = &self.jobs.list[idx];
                eprintln!("[{}] {}", j.id, j.last);
            }
            return 0;
        }
        let st = self.jobs.wait_fg(idx);
        last_err.unwrap_or(st)
    }

    fn spawn_one(
        &mut self,
        st: &Stage,
        io: (Fd, Fd, Fd),
        pgid: Option<Pid>,
        control: bool,
    ) -> Result<Pid, i32> {
        let (i, o, e) = redirect(&st.redirs, io).map_err(|e| {
            err(e);
            1
        })?;
        let mut c = std::process::Command::new(&st.argv[0]);
        c.args(&st.argv[1..])
            .env_clear()
            .envs(&self.vars)
            .envs(st.env.iter().cloned());
        c.stdin(stdio(i)).stdout(stdio(o)).stderr(stdio(e));
        if control {
            use std::os::unix::process::CommandExt;
            c.process_group(pgid.map_or(0, Pid::as_raw));
        }
        match c.spawn() {
            Ok(child) => Ok(Pid::from_raw(child.id() as i32)), // reaped by the job table, not Child
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                err(format_args!("command not found: {}", st.argv[0]));
                Err(127)
            }
            Err(e) => {
                err(format_args!("{}: {}", st.argv[0], io_msg(&e)));
                Err(126)
            }
        }
    }

    /// Run `argv` as a foreground job with stdout captured (ee/eee); `None` when it could not start.
    pub fn run_captured(&mut self, argv: Vec<String>, env: Vec<(String, String)>) -> (i32, String) {
        let Ok((mut r, w)) = io::pipe() else {
            return (1, String::new());
        };
        let reader = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = r.read_to_string(&mut s);
            s
        });
        let text = argv.join(" ");
        let redirs = self.pending_in.take().map(Rd::In).into_iter().collect();
        let stage = Stage { argv, env, redirs };
        let saved = self.capture.replace(w.into());
        let control = self.jobs.control && saved.is_none();
        let before = self.jobs.pgids();
        let mut st = self.spawn(vec![stage], &text, false, control);
        self.capture = saved;
        // stopped while its stdout is ours: the reader would wait forever, so end it
        if let Some(s) = self.jobs.kill_stopped(&text, &before) {
            st = s;
        }
        (st, reader.join().unwrap_or_default())
    }
}
