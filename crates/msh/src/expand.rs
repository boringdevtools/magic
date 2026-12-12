//! Alias text expansion (D4), parameters, `~`, field splitting (D2) and globs (D3) (T4).
use crate::ast::{List, Part, Word};
use crate::config::Vars;
use crate::glob;
use std::borrow::Cow;
use std::collections::BTreeMap;

#[derive(Debug, PartialEq)]
pub struct Error(pub String);

/// Runs a `$(…)` list and returns its stdout.
pub trait Subst {
    fn run(&mut self, list: &List) -> Result<String, Error>;
}

fn is_sep(c: u8) -> bool {
    matches!(c, b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')')
}

/// End of the shell word starting at `i` (quotes and backslashes skipped as units).
fn word_end(s: &str, mut i: usize) -> usize {
    let b = s.as_bytes();
    while i < b.len() && !b[i].is_ascii_whitespace() && !is_sep(b[i]) {
        match b[i] {
            b'\\' => i += 2,
            q @ (b'\'' | b'"') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if q == b'"' && b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    i.min(b.len())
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

fn is_plain(w: &str) -> bool {
    !w.is_empty() && !w.contains(['\'', '"', '\\', '$', '`', '~'])
}

/// Replace `name` by its body; the body's first word may be one more alias (once), never one already used.
fn resolve(name: &str, aliases: &BTreeMap<String, String>) -> String {
    let mut seen = vec![name.to_string()];
    let mut body = aliases[name].clone();
    for _ in 0..1 {
        let start = body.len() - body.trim_start().len();
        let end = word_end(&body, start);
        let first = &body[start..end];
        if is_plain(first)
            && !seen.iter().any(|s| s == first)
            && let Some(next) = aliases.get(first)
        {
            seen.push(first.to_string());
            body = format!("{}{}{}", &body[..start], next, &body[end..]);
            continue;
        }
        break;
    }
    body
}

/// D4: expand aliases at command positions of a raw line. Quoted words and arguments stay.
pub fn alias_text<'a>(line: &'a str, aliases: &BTreeMap<String, String>) -> Cow<'a, str> {
    if aliases.is_empty() {
        return Cow::Borrowed(line);
    }
    let b = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut changed = false;
    let mut cmd = true;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            out.push(c as char);
            i += 1;
        } else if is_sep(c) {
            let j = i + 1;
            out.push(c as char);
            i = j;
            match c {
                b';' | b'|' | b'&' | b'(' => {
                    // `>&` / `<&` handled below; `&` after `>` never reaches here
                    cmd = true;
                }
                b'>' | b'<' => {
                    if i < b.len() && b[i] == b'&' {
                        out.push('&');
                        i += 1;
                    }
                    // the redirect target is a plain word
                    while i < b.len() && b[i].is_ascii_whitespace() {
                        out.push(b[i] as char);
                        i += 1;
                    }
                    let e = word_end(line, i);
                    out.push_str(&line[i..e]);
                    i = e;
                }
                _ => {}
            }
        } else {
            let e = word_end(line, i);
            let w = &line[i..e];
            if cmd && is_plain(w) && aliases.contains_key(w) {
                out.push_str(&resolve(w, aliases));
                changed = true;
                cmd = false;
            } else {
                out.push_str(w);
                // `A=1 cmd`: assignments keep the command position
                cmd = cmd && is_assign(w);
            }
            i = e;
        }
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(line)
    }
}

#[derive(Default)]
struct Field {
    text: String,
    pat: String,
    glob: bool,
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '*' | '?' | '[') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

struct Builder<'a> {
    out: Vec<Field>,
    cur: Option<Field>,
    sh: &'a Vars,
    sub: &'a mut dyn Subst,
}

impl Builder<'_> {
    fn lit(&mut self, s: &str) {
        let f = self.cur.get_or_insert_with(Field::default);
        f.text.push_str(s);
        f.pat.push_str(&escape(s));
    }
    fn ensure(&mut self) {
        self.cur.get_or_insert_with(Field::default);
    }
    fn raw_glob(&mut self, s: &str) {
        let f = self.cur.get_or_insert_with(Field::default);
        f.text.push_str(s);
        f.pat.push_str(s);
        f.glob = true;
    }
    fn brk(&mut self) {
        if let Some(f) = self.cur.take() {
            self.out.push(f);
        }
    }
    fn split_text(&mut self, s: &str) {
        for (i, piece) in s.split([' ', '\t', '\n']).enumerate() {
            if i > 0 {
                self.brk();
            }
            if !piece.is_empty() {
                self.lit(piece);
            }
        }
    }
    fn param(&mut self, v: &str, quoted: bool) {
        if quoted {
            self.ensure();
            self.lit(v);
        } else if !v.is_empty() {
            self.lit(v);
        }
    }
    fn part(&mut self, p: &Part, quoted: bool) -> Result<(), Error> {
        match p {
            Part::Lit(s) | Part::Quoted(s) => {
                self.ensure();
                self.lit(s);
            }
            Part::Dq(ps) => {
                if !matches!(ps.as_slice(), [Part::Special('@')]) {
                    self.ensure();
                }
                for p in ps {
                    self.part(p, true)?;
                }
            }
            Part::Var(n) => {
                let v = self.sh.get(n).unwrap_or("").to_string();
                self.param(&v, quoted);
            }
            Part::VarDefault(n, w) => {
                let v = match self.sh.get(n).filter(|v| !v.is_empty()) {
                    Some(v) => v.to_string(),
                    None => word_string_with(w, self.sh, self.sub)?,
                };
                self.param(&v, quoted);
            }
            Part::Special('@') => {
                let args = self.sh.args();
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        self.brk();
                    }
                    self.ensure();
                    self.lit(a);
                }
            }
            Part::Special(c) => {
                let v = self.sh.get(&c.to_string()).unwrap_or("").to_string();
                self.param(&v, quoted);
            }
            Part::Subst(l) => {
                let o = self.sub.run(l)?;
                let o = o.trim_end_matches('\n');
                if quoted {
                    self.ensure();
                    self.lit(o);
                } else {
                    self.split_text(o);
                }
            }
            Part::Tilde => {
                let h = self.sh.get("HOME").unwrap_or("~").to_string();
                self.ensure();
                self.lit(&h);
            }
            Part::Glob(g) => self.raw_glob(g),
        }
        Ok(())
    }
}

fn word_string_with(w: &Word, sh: &Vars, sub: &mut dyn Subst) -> Result<String, Error> {
    let mut b = Builder {
        out: vec![],
        cur: None,
        sh,
        sub,
    };
    for p in &w.0 {
        b.part(p, true)?;
    }
    b.brk();
    Ok(b.out
        .iter()
        .map(|f| f.text.as_str())
        .collect::<Vec<_>>()
        .join(" "))
}

/// One word as one string: no splitting, no globbing, `$(…)` is an error (for assignments, `source`).
pub fn word_str(w: &Word, sh: &Vars) -> Result<String, Error> {
    struct No;
    impl Subst for No {
        fn run(&mut self, _: &List) -> Result<String, Error> {
            Err(Error("command substitution not allowed here".into()))
        }
    }
    word_string_with(w, sh, &mut No)
}

/// D2/D3: expand words to argv fields (params, `~`, `$(…)` splitting, `"$@"`, globs).
pub fn words(ws: &[Word], sh: &Vars, sub: &mut dyn Subst) -> Result<Vec<String>, Error> {
    let mut res = Vec::new();
    for w in ws {
        let mut b = Builder {
            out: vec![],
            cur: None,
            sh,
            sub,
        };
        for p in &w.0 {
            b.part(p, false)?;
        }
        b.brk();
        for f in b.out {
            if f.glob {
                res.extend(glob::expand(&f.pat, &glob::fs_read_dir));
            } else {
                res.push(f.text);
            }
        }
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Part::{self, *};

    fn al(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn a(line: &str, m: &BTreeMap<String, String>) -> String {
        alias_text(line, m).into_owned()
    }

    #[test]
    fn alias_rows() {
        let m = al(&[
            ("gst", "git status"),
            ("l", "ll"),
            ("ll", "ls -l"),
            ("a", "a -x"),
        ]);
        assert_eq!(a("gst", &m), "git status");
        assert_eq!(a("gst -s && gst", &m), "git status -s && git status");
        assert_eq!(a("echo gst", &m), "echo gst");
        assert_eq!(a("l", &m), "ls -l");
        assert_eq!(a("a", &m), "a -x");
        assert_eq!(a("'gst'", &m), "'gst'");
        assert_eq!(a("\"gst\" x", &m), "\"gst\" x");
        assert_eq!(a("ls | gst; gst", &m), "ls | git status; git status");
        assert_eq!(a("FOO=1 gst", &m), "FOO=1 git status");
        assert_eq!(a("echo > gst", &m), "echo > gst");
        assert_eq!(a("echo $(gst)", &m), "echo $(git status)");
        assert!(matches!(alias_text("ls", &m), Cow::Borrowed(_)));
    }

    struct Fake(&'static str);
    impl super::Subst for Fake {
        fn run(&mut self, _: &List) -> Result<String, Error> {
            Ok(self.0.to_string())
        }
    }

    fn vars(kv: &[(&str, &str)]) -> Vars {
        Vars(
            kv.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
        )
    }
    fn w(p: Vec<crate::ast::Part>) -> Word {
        Word(p)
    }
    fn ex(ws: &[Word], v: &Vars, out: &'static str) -> Vec<String> {
        words(ws, v, &mut Fake(out)).unwrap()
    }
    fn empty_list() -> List {
        List(vec![])
    }

    #[test]
    fn var_not_split() {
        let v = vars(&[("X", "a b")]);
        assert_eq!(ex(&[w(vec![Var("X".into())])], &v, ""), ["a b"]);
    }

    #[test]
    fn subst_split_and_quoted() {
        let v = vars(&[]);
        let s = w(vec![Part::Subst(empty_list())]);
        assert_eq!(ex(&[s], &v, "a b\nc\n"), ["a", "b", "c"]);
        let q = w(vec![Dq(vec![Part::Subst(empty_list())])]);
        assert_eq!(ex(&[q], &v, "a b\nc\n"), ["a b\nc"]);
    }

    #[test]
    fn at_fields() {
        let mut v = vars(&[]);
        v.set_params("msh", &["x".into(), "y z".into()]);
        let q = w(vec![Dq(vec![Special('@')])]);
        assert_eq!(ex(&[w(vec![Dq(vec![Special('@')])])], &v, ""), ["x", "y z"]);
        assert_eq!(ex(&[w(vec![Special('@')])], &v, ""), ["x", "y z"]);
        let mut v0 = vars(&[]);
        v0.set_params("msh", &[]);
        assert!(ex(&[q], &v0, "").is_empty());
        assert_eq!(ex(&[w(vec![Special('1')])], &v, ""), ["x"]);
        assert_eq!(ex(&[w(vec![Special('#')])], &v, ""), ["2"]);
    }

    #[test]
    fn empty_rules() {
        let v = vars(&[("EMPTY", "")]);
        assert!(ex(&[w(vec![Var("EMPTY".into())])], &v, "").is_empty());
        assert!(ex(&[w(vec![Var("NOPE".into())])], &v, "").is_empty());
        assert_eq!(ex(&[w(vec![Dq(vec![Var("EMPTY".into())])])], &v, ""), [""]);
        assert_eq!(ex(&[w(vec![Quoted(String::new())])], &v, ""), [""]);
    }

    #[test]
    fn default_tilde_status() {
        let mut v = vars(&[("HOME", "/h")]);
        v.set_params("msh", &[]);
        v.set_status(3);
        let d = w(vec![VarDefault("1".into(), w(vec![Lit("def".into())]))]);
        assert_eq!(ex(&[d], &v, ""), ["def"]);
        assert_eq!(ex(&[w(vec![Tilde, Lit("/x".into())])], &v, ""), ["/h/x"]);
        assert_eq!(ex(&[w(vec![Special('?')])], &v, ""), ["3"]);
    }

    #[test]
    fn concat_and_glob() {
        let d = tempfile::tempdir().unwrap();
        for n in ["a.rs", "b.rs", ".h.rs", "q.txt"] {
            std::fs::write(d.path().join(n), "").unwrap();
        }
        let dir = d.path().to_str().unwrap().to_string();
        let v = vars(&[("D", &dir)]);
        let g = w(vec![Var("D".into()), Lit("/".into()), Glob("*.rs".into())]);
        assert_eq!(
            ex(&[g], &v, ""),
            [format!("{dir}/a.rs"), format!("{dir}/b.rs")]
        );
        let q = w(vec![Var("D".into()), Dq(vec![Lit("/*.rs".into())])]);
        assert_eq!(ex(&[q], &v, ""), [format!("{dir}/*.rs")]);
        let nomatch = w(vec![Glob("zz*".into())]);
        assert_eq!(ex(&[nomatch], &v, ""), ["zz*"]);
    }

    #[test]
    fn word_str_rejects_subst() {
        let v = vars(&[]);
        assert!(word_str(&w(vec![Part::Subst(empty_list())]), &v).is_err());
        assert_eq!(
            word_str(&w(vec![Lit("a".into()), Quoted("b".into())]), &v),
            Ok("ab".into())
        );
    }
}
