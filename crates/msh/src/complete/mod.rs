//! Completion: context from the text before the cursor, candidates, merge (T8).
pub mod cobra;
pub mod sources;

use crate::config::CompleteCfg;
use crate::lex::{self, Kind};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// One menu entry; `text` replaces the word from `Candidates::start` (already quoted/escaped).
#[derive(Debug, PartialEq, Clone)]
pub struct Cand {
    pub text: String,
    pub desc: String,
    pub dir: bool,
}

#[derive(Debug, PartialEq, Clone, Default)]
pub struct Candidates {
    /// Byte offset where the replaced word starts.
    pub start: usize,
    /// Cursor offset (end of the replaced range).
    pub end: usize,
    pub items: Vec<Cand>,
    /// Quote the user opened and has not closed.
    pub quote: Option<u8>,
    pub no_space: bool,
}

/// Result of `Candidates::merge`: `insert` replaces `start..cursor`; `menu` is non-empty for several candidates.
#[derive(Debug, PartialEq)]
pub struct Merged {
    pub insert: String,
    pub menu: Vec<Cand>,
}

impl Candidates {
    pub fn merge(&self) -> Option<Merged> {
        match self.items.as_slice() {
            [] => None,
            [c] => {
                let mut s = c.text.clone();
                if !c.dir {
                    if let Some(q) = self.quote {
                        s.push(q as char);
                    }
                    if !self.no_space {
                        s.push(' ');
                    }
                }
                Some(Merged {
                    insert: s,
                    menu: vec![],
                })
            }
            items => {
                let mut p = items[0].text.as_str();
                for c in &items[1..] {
                    let n = p
                        .chars()
                        .zip(c.text.chars())
                        .take_while(|(a, b)| a == b)
                        .map(|(a, _)| a.len_utf8())
                        .sum();
                    p = &p[..n];
                }
                Some(Merged {
                    insert: p.to_string(),
                    menu: items.to_vec(),
                })
            }
        }
    }
}

pub trait Complete {
    fn complete(&mut self, text: &str, cursor: usize) -> Candidates;
}

#[derive(Debug, PartialEq)]
pub enum Pos {
    Command,
    Arg,
    /// Redirect target.
    Path,
    /// Nothing to complete (here-doc delimiter, comment).
    None,
}

#[derive(Debug, PartialEq)]
pub struct Ctx {
    /// Byte offset of the word being completed.
    pub start: usize,
    pub pos: Pos,
    /// Unquoted text of the word before the cursor.
    pub word: String,
    pub quote: Option<u8>,
    /// Command name and the earlier words of its argv, unquoted (assignments dropped).
    pub cmd: String,
    pub args: Vec<String>,
}

/// Unquotes a raw word; returns the value and the quote left open at its end.
pub fn unquote(raw: &str) -> (String, Option<u8>) {
    let mut out = String::new();
    let mut q: Option<u8> = None;
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        match (q, c) {
            (None, '\\') => out.extend(it.next()),
            (None, '\'' | '"') => q = Some(c as u8),
            (Some(b'\''), '\'') => q = None,
            (Some(b'"'), '"') => q = None,
            (Some(b'"'), '\\') => match it.peek() {
                Some(&n) if matches!(n, '"' | '\\' | '$' | '`') => {
                    out.push(n);
                    it.next();
                }
                _ => out.push('\\'),
            },
            _ => out.push(c),
        }
    }
    (out, q)
}

fn is_assign(w: &str) -> bool {
    match w.split_once('=') {
        Some((k, _)) => {
            !k.is_empty()
                && !k.starts_with(|c: char| c.is_ascii_digit())
                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        None => false,
    }
}

/// Context of the cursor; only `text[..cursor]` counts.
pub fn context(text: &str, cursor: usize) -> Ctx {
    let before = &text[..cursor.min(text.len())];
    let lx = lex::lex(before);
    let mut toks: Vec<_> = lx
        .toks
        .iter()
        .filter(|t| t.kind != Kind::Comment)
        .copied()
        .collect();
    let cur = match toks.last() {
        Some(t) if t.kind == Kind::Word && t.end == before.len() => toks.pop(),
        _ => None,
    };
    let (start, raw) = cur.map_or((before.len(), ""), |t| (t.start, t.text(before)));
    let mut words: Vec<String> = vec![];
    let mut skip = false;
    let mut none = false;
    for t in &toks {
        match t.kind {
            Kind::Newline => {
                words.clear();
                skip = false;
            }
            Kind::Op => {
                let o = t.text(before);
                if o == "<<" || o == "<<-" {
                    skip = true;
                    none = true;
                } else if o.ends_with('>') || o.ends_with('<') || o.ends_with(">|") {
                    skip = true;
                    none = false;
                } else if o.contains(['<', '>']) && !o.ends_with('(') {
                    // `2>&1`, `<&3`: complete by itself
                } else {
                    words.clear();
                    skip = false;
                }
            }
            Kind::Word => {
                if skip {
                    skip = false;
                } else {
                    words.push(unquote(t.text(before)).0);
                }
            }
            _ => {}
        }
    }
    let (word, quote) = unquote(raw);
    let drop = words.iter().take_while(|w| is_assign(w)).count();
    words.drain(..drop);
    let pos = if skip {
        if none { Pos::None } else { Pos::Path }
    } else if words.is_empty() {
        Pos::Command
    } else {
        Pos::Arg
    };
    let mut it = words.into_iter();
    Ctx {
        start,
        pos,
        word,
        quote,
        cmd: it.next().unwrap_or_default(),
        args: it.collect(),
    }
}

/// Quotes `value` for insertion in the word context `quote` (`None` = backslash escapes).
pub fn quote_word(value: &str, quote: Option<u8>) -> String {
    let mut s = String::new();
    match quote {
        Some(q) => {
            s.push(q as char);
            for c in value.chars() {
                if q == b'"' && matches!(c, '"' | '\\' | '$' | '`') {
                    s.push('\\');
                }
                s.push(c);
            }
        }
        None => {
            for c in value.chars() {
                if " \t'\"\\$`&|;<>()*?[]{}#!".contains(c) {
                    s.push('\\');
                }
                s.push(c);
            }
        }
    }
    s
}

/// Completer used by the editor: sources + config; `names` = aliases, fns, builtins.
pub struct Completer {
    pub cfg: CompleteCfg,
    pub names: Vec<String>,
    pub path_cmds: Arc<Vec<String>>,
    pub cwd: Option<PathBuf>,
    pub home: Option<PathBuf>,
}

impl Completer {
    pub fn new(cfg: CompleteCfg) -> Self {
        Completer {
            cfg,
            names: vec![],
            path_cmds: Arc::new(vec![]),
            cwd: None,
            home: None,
        }
    }

    fn cwd(&self) -> PathBuf {
        self.cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn path_cands(&self, cx: &Ctx, dirs_only: bool) -> Vec<Cand> {
        let home = self
            .home
            .clone()
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from));
        sources::paths(&cx.word, &self.cwd(), home.as_deref(), dirs_only)
            .into_iter()
            .map(|p| Cand {
                text: quote_word(&p.value, cx.quote),
                desc: String::new(),
                dir: p.dir,
            })
            .collect()
    }

    fn plain(&self, cx: &Ctx, names: Vec<String>) -> Vec<Cand> {
        names
            .into_iter()
            .map(|n| Cand {
                text: quote_word(&n, cx.quote),
                desc: String::new(),
                dir: false,
            })
            .collect()
    }
}

impl Complete for Completer {
    fn complete(&mut self, text: &str, cursor: usize) -> Candidates {
        let cx = context(text, cursor);
        let mut out = Candidates {
            start: cx.start,
            end: cursor,
            quote: cx.quote,
            ..Default::default()
        };
        let cwd = self.cwd();
        out.items = match cx.pos {
            Pos::None => vec![],
            Pos::Path => self.path_cands(&cx, false),
            Pos::Command if cx.word.contains('/') => self.path_cands(&cx, false),
            Pos::Command => {
                let v = sources::commands(&cx.word, &self.names, &self.path_cmds);
                self.plain(&cx, v)
            }
            Pos::Arg if cx.word.contains('$') => vec![],
            Pos::Arg if cx.cmd == "git" && cx.args.is_empty() => {
                let v = sources::git_subcommands(&cx.word);
                self.plain(&cx, v)
            }
            Pos::Arg
                if cx.cmd == "git"
                    && cx.args.len() == 1
                    && sources::GIT_REF_CMDS.contains(&cx.args[0].as_str()) =>
            {
                let v = sources::git_refs(&cwd, &cx.word);
                self.plain(&cx, v)
            }
            Pos::Arg if self.cfg.cobra.contains(&cx.cmd) => {
                let mut words = vec![cx.cmd.clone()];
                words.extend(cx.args.iter().cloned());
                let argv = cobra::argv(&words, &cx.word);
                let t = Duration::from_millis(self.cfg.timeout_ms);
                match cobra::run(&cx.cmd, &argv, Some(&cwd), t) {
                    Some(o) => {
                        let (items, d) = cobra::parse(&o);
                        out.no_space = d.no_space();
                        if d.error() {
                            vec![]
                        } else if d.dirs_only() {
                            self.path_cands(&cx, true)
                        } else if items.is_empty() && !d.no_file() {
                            self.path_cands(&cx, false)
                        } else {
                            items
                                .into_iter()
                                .map(|c| Cand {
                                    text: quote_word(&c.text, cx.quote),
                                    ..c
                                })
                                .collect()
                        }
                    }
                    None => self.path_cands(&cx, false),
                }
            }
            Pos::Arg => self.path_cands(&cx, false),
        };
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn cx(s: &str) -> Ctx {
        context(s, s.len())
    }

    #[test]
    fn contexts() {
        let c = cx("gi");
        assert_eq!((c.pos, c.word.as_str(), c.start), (Pos::Command, "gi", 0));
        let c = cx("git ch");
        assert_eq!(
            (c.pos, c.cmd.as_str(), c.args.len(), c.word.as_str()),
            (Pos::Arg, "git", 0, "ch")
        );
        let c = cx("cat src/ma");
        assert_eq!((c.pos, c.word.as_str(), c.start), (Pos::Arg, "src/ma", 4));
        let c = cx("ls \"my d");
        assert_eq!((c.word.as_str(), c.quote, c.start), ("my d", Some(b'"'), 3));
        assert_eq!(cx("a && b").pos, Pos::Command);
        assert_eq!(cx("a | ").pos, Pos::Command);
        assert_eq!(cx("X=1 cm").pos, Pos::Command);
        assert_eq!(cx("X=1 ").pos, Pos::Command);
        assert_eq!(cx("echo hi > fo").pos, Pos::Path);
        assert_eq!(cx("cat 2>&1 fo").pos, Pos::Arg);
        assert_eq!(cx("ls ").word, "");
        let c = context("git checkout main", 6);
        assert_eq!((c.pos, c.word.as_str()), (Pos::Arg, "ch"));
        let c = cx("ls a\\ b");
        assert_eq!(c.word, "a b");
    }

    fn tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("src/my dir")).unwrap();
        fs::write(d.path().join("src/main.rs"), "").unwrap();
        d
    }

    fn completer(d: &Path) -> Completer {
        let mut c = Completer::new(CompleteCfg::default());
        c.cwd = Some(d.to_path_buf());
        c.home = Some(d.to_path_buf());
        c
    }

    fn texts(c: &Candidates) -> Vec<&str> {
        c.items.iter().map(|i| i.text.as_str()).collect()
    }

    #[test]
    fn escapes_and_quotes() {
        let d = tree();
        let mut c = completer(d.path());
        let r = c.complete("cat src/m", 9);
        assert_eq!(texts(&r), vec!["src/main.rs", "src/my\\ dir/"]);
        assert!(r.items[1].dir);
        let r = c.complete("cat \"src/my", 11);
        assert_eq!(r.start, 4);
        assert_eq!(texts(&r), vec!["\"src/my dir/"]);
        assert_eq!(r.merge().unwrap().insert, "\"src/my dir/");
        let r = c.complete("cat ~/sr", 8);
        assert_eq!(texts(&r), vec!["~/src/"]);
    }

    #[test]
    fn commands_from_names() {
        let mut c = completer(Path::new("/"));
        c.names = vec!["ll".into(), "cd".into()];
        c.path_cmds = Arc::new(vec!["ll".into(), "ls".into(), "cat".into()]);
        assert_eq!(texts(&c.complete("l", 1)), vec!["ll", "ls"]);
    }

    #[test]
    fn git_args() {
        let d = tempfile::tempdir().unwrap();
        let mut c = completer(d.path());
        assert_eq!(
            texts(&c.complete("git ch", 6)),
            vec!["checkout", "cherry-pick"]
        );
        let g = |a: &[&str]| {
            let o = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(a)
                .current_dir(d.path())
                .output()
                .unwrap();
            assert!(o.status.success());
        };
        g(&["init", "-q"]);
        g(&["commit", "-q", "--allow-empty", "-m", "x"]);
        g(&["branch", "feat/a"]);
        g(&["branch", "fix/b"]);
        g(&["tag", "v1"]);
        assert_eq!(
            texts(&c.complete("git checkout f", 14)),
            vec!["feat/a", "fix/b"]
        );
        fs::write(d.path().join("file.txt"), "").unwrap();
        assert_eq!(texts(&c.complete("git add fi", 10)), vec!["file.txt"]);
    }

    #[test]
    fn cobra_directives() {
        use std::os::unix::fs::PermissionsExt;
        let d = tree();
        let stub = d.path().join("kubectl");
        fs::write(&stub, "#!/bin/sh\nprintf 'pods\\tlist pods\\npoddisruptionbudgets\\n:%s\\n' \"${DIRECTIVE:-4}\"\n").unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        let mut c = completer(d.path());
        c.cfg.cobra = vec![stub.to_string_lossy().into_owned()];
        let line = format!("{} get po", stub.display());
        let r = c.complete(&line, line.len());
        assert_eq!(texts(&r), vec!["pods", "poddisruptionbudgets"]);
        assert_eq!(r.items[0].desc, "list pods");
        // not configured → paths
        c.cfg.cobra = vec![];
        assert!(c.complete(&line, line.len()).items.is_empty());
    }

    #[test]
    fn merge_rules() {
        let cand = |t: &str, dir| Cand {
            text: t.into(),
            desc: String::new(),
            dir,
        };
        let one = Candidates {
            items: vec![cand("main.rs", false)],
            ..Default::default()
        };
        assert_eq!(one.merge().unwrap().insert, "main.rs ");
        let dir = Candidates {
            items: vec![cand("src/", true)],
            ..Default::default()
        };
        assert_eq!(dir.merge().unwrap().insert, "src/");
        let ns = Candidates {
            items: vec![cand("a=", false)],
            no_space: true,
            ..Default::default()
        };
        assert_eq!(ns.merge().unwrap().insert, "a=");
        let q = Candidates {
            items: vec![cand("\"a b", false)],
            quote: Some(b'"'),
            ..Default::default()
        };
        assert_eq!(q.merge().unwrap().insert, "\"a b\" ");
        let many = Candidates {
            items: vec![cand("feat/a", false), cand("feat/b", false)],
            ..Default::default()
        };
        let m = many.merge().unwrap();
        assert_eq!((m.insert.as_str(), m.menu.len()), ("feat/", 2));
        assert!(Candidates::default().merge().is_none());
    }

    #[test]
    fn candidates_end_at_cursor() {
        let mut c = Completer::new(CompleteCfg::default());
        c.cwd = Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")));
        let r = c.complete("ls src/ma x", 9);
        assert_eq!((r.start, r.end), (3, 9));
        assert!(r.items.iter().any(|i| i.text == "src/main.rs"), "{r:?}");
    }
}
