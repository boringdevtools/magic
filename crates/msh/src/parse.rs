//! Recursive descent over `lex` tokens -> `Line` (T3). Grammar and fallback rules: shell-3-plan.md.
//! `Part::Glob` holds only the pattern pieces (`*`, `?`, `[ab]`); the literal rest of a word stays `Lit`.
use crate::ast::{AndOr, Command, Line, List, Op, Part, Pipeline, Reason, Redirect, Sep, Word};
use crate::fallback;
use crate::lex::{self, Kind, Tok};

/// `pos` is a byte offset into the parsed text (0-based column of a one-line buffer).
#[derive(Debug, PartialEq)]
pub struct ParseError {
    pub pos: usize,
    pub msg: String,
}

enum Fail {
    Fb(Reason),
    Err(ParseError),
}

type R<T> = Result<T, Fail>;

fn err<T>(pos: usize, msg: impl Into<String>) -> R<T> {
    Err(Fail::Err(ParseError {
        pos,
        msg: msg.into(),
    }))
}

pub fn parse_line(text: &str) -> Result<Line, ParseError> {
    match parse_at(text, 0) {
        Ok(list) if list.0.is_empty() => Ok(Line::Empty),
        Ok(list) => Ok(Line::Native(list)),
        Err(Fail::Fb(reason)) => Ok(Line::Fallback {
            text: text.to_string(),
            reason,
        }),
        Err(Fail::Err(e)) => Err(e),
    }
}

/// True when Enter must continue the buffer (open quote, trailing `\`, `|`, `&&`, open reserved word, here-doc).
pub fn incomplete(text: &str) -> bool {
    let lx = lex::lex(text);
    if lx.open.is_some() || fallback::scan(text, &lx.toks).depth > 0 {
        return true;
    }
    let last = lx
        .toks
        .iter()
        .rev()
        .find(|t| !matches!(t.kind, Kind::Newline | Kind::Comment));
    last.is_some_and(|t| t.kind == Kind::Op && matches!(t.text(text), "|" | "&&" | "||" | "|&"))
}

/// Parses `src` (a slice starting at byte `base` of the whole line) into a list.
fn parse_at(src: &str, base: usize) -> R<List> {
    let lx = lex::lex(src);
    if let Some(r) = fallback::reason(src, &lx.toks) {
        return Err(Fail::Fb(r));
    }
    if let Some(open) = lx.open {
        return err(
            base + src.len(),
            format!("unexpected end of input ({open:?})"),
        );
    }
    let toks = lx
        .toks
        .into_iter()
        .filter(|t| !matches!(t.kind, Kind::Comment | Kind::Body))
        .collect();
    let mut p = P {
        src,
        base,
        toks,
        i: 0,
    };
    let list = p.list()?;
    match p.peek() {
        Some(t) => p.unexpected(t),
        None => Ok(list),
    }
}

struct P<'a> {
    src: &'a str,
    base: usize,
    toks: Vec<Tok>,
    i: usize,
}

impl P<'_> {
    fn peek(&self) -> Option<Tok> {
        self.toks.get(self.i).copied()
    }
    fn op(&self) -> Option<&str> {
        self.peek()
            .filter(|t| t.kind == Kind::Op)
            .map(|t| t.text(self.src))
    }
    fn skip_nl(&mut self) {
        while self.peek().is_some_and(|t| t.kind == Kind::Newline) {
            self.i += 1;
        }
    }
    fn unexpected<T>(&self, t: Tok) -> R<T> {
        let what = if t.kind == Kind::Newline {
            "newline"
        } else {
            t.text(self.src)
        };
        err(self.base + t.start, format!("unexpected `{what}`"))
    }
    fn end<T>(&self) -> R<T> {
        err(self.base + self.src.len(), "unexpected end of input")
    }

    fn list(&mut self) -> R<List> {
        let mut items = Vec::new();
        loop {
            self.skip_nl();
            if self.peek().is_none() {
                return Ok(List(items));
            }
            let ao = self.and_or()?;
            let sep = match self.op() {
                Some("&") => Sep::Bg,
                Some(";") => Sep::Seq,
                _ if self.peek().is_none_or(|t| t.kind == Kind::Newline) => Sep::Seq,
                _ => return self.unexpected(self.peek().expect("checked")),
            };
            self.i += usize::from(self.peek().is_some());
            items.push((ao, sep));
        }
    }

    fn and_or(&mut self) -> R<AndOr> {
        let first = self.pipeline()?;
        let mut rest = Vec::new();
        while let Some(op) = self.op().and_then(|o| match o {
            "&&" => Some(Op::And),
            "||" => Some(Op::Or),
            _ => None,
        }) {
            self.i += 1;
            self.skip_nl();
            rest.push((op, self.pipeline()?));
        }
        Ok(AndOr { first, rest })
    }

    fn pipeline(&mut self) -> R<Pipeline> {
        let mut cmds = vec![self.command()?];
        while self.op() == Some("|") {
            self.i += 1;
            self.skip_nl();
            cmds.push(self.command()?);
        }
        Ok(Pipeline(cmds))
    }

    fn command(&mut self) -> R<Command> {
        let mut c = Command {
            assigns: Vec::new(),
            words: Vec::new(),
            redirs: Vec::new(),
        };
        while let Some(t) = self.peek() {
            let text = t.text(self.src);
            let at = self.base + t.start;
            match t.kind {
                Kind::Word => {
                    self.i += 1;
                    match assign_name(text) {
                        Some(n) if c.words.is_empty() => {
                            let v = word(&text[n.len() + 1..], at + n.len() + 1)?;
                            c.assigns.push((n.to_string(), v));
                        }
                        _ => c.words.push(word(text, at)?),
                    }
                }
                Kind::Op if text == "2>&1" => {
                    self.i += 1;
                    c.redirs.push(Redirect::ErrToOut);
                }
                Kind::Op if matches!(text, ">" | ">>" | "<" | "2>" | "2>>") => {
                    self.i += 1;
                    let Some(w) = self.peek().filter(|w| w.kind == Kind::Word) else {
                        return match self.peek() {
                            Some(n) => self.unexpected(n),
                            None => self.end(),
                        };
                    };
                    self.i += 1;
                    let w = word(w.text(self.src), self.base + w.start)?;
                    c.redirs.push(match text {
                        ">" => Redirect::Out(w),
                        ">>" => Redirect::Append(w),
                        "<" => Redirect::In(w),
                        "2>" => Redirect::Err(w),
                        _ => Redirect::ErrAppend(w),
                    });
                }
                _ => break,
            }
        }
        if c.assigns.is_empty() && c.words.is_empty() && c.redirs.is_empty() {
            return match self.peek() {
                Some(t) => self.unexpected(t),
                None => self.end(),
            };
        }
        Ok(c)
    }
}

fn is_name(s: &str) -> bool {
    let mut cs = s.chars();
    cs.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn assign_name(w: &str) -> Option<&str> {
    w.split_once('=').map(|(n, _)| n).filter(|n| is_name(n))
}

#[derive(Clone, Copy, PartialEq)]
enum Ctx {
    Bare,
    /// Inside `${x:-…}`: blanks are literal, no globs.
    Brace,
}

fn push_lit(parts: &mut Vec<Part>, s: &str) {
    if let Some(Part::Lit(l)) = parts.last_mut() {
        l.push_str(s);
    } else if !s.is_empty() {
        parts.push(Part::Lit(s.to_string()));
    }
}

/// One raw word (quotes included) at byte `at` of the line.
fn word(s: &str, at: usize) -> R<Word> {
    Ok(Word(parts(s, at, Ctx::Bare)?))
}

fn char_at(s: &str, i: usize) -> &str {
    let n = s[i..].chars().next().map_or(0, char::len_utf8);
    &s[i..i + n]
}

fn parts(s: &str, at: usize, ctx: Ctx) -> R<Vec<Part>> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    if s.starts_with('~') && matches!(b.get(1), None | Some(b'/')) {
        out.push(Part::Tilde);
        i = 1;
    }
    while i < b.len() {
        match b[i] {
            b'\\' if b.get(i + 1) == Some(&b'\n') => i += 2,
            b'\\' => {
                let c = char_at(s, i + 1);
                push_lit(&mut out, c);
                i += 1 + c.len();
            }
            b'\'' => {
                let end = lex::scan_single(b, i + 1).or_else(|_| err(at + i, "unterminated '"))?;
                out.push(Part::Quoted(s[i + 1..end - 1].to_string()));
                i = end;
            }
            b'"' => {
                let end = lex::scan_double(b, i + 1).or_else(|_| err(at + i, "unterminated \""))?;
                out.push(Part::Dq(dq(&s[i + 1..end - 1], at + i + 1)?));
                i = end;
            }
            b'$' => i = dollar(s, i, at, &mut out)?,
            b'`' => return Err(Fail::Fb(Reason::Arith)),
            b'*' | b'?' if ctx == Ctx::Bare => {
                out.push(Part::Glob(s[i..i + 1].to_string()));
                i += 1;
            }
            b'[' if ctx == Ctx::Bare => {
                let from = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'!' | b'^'))) + 1;
                match b
                    .get(from..)
                    .and_then(|r| r.iter().position(|&c| c == b']'))
                {
                    // `$`, quotes, `\` inside: not a plain bracket glob; `[` stays literal and the
                    // rest is parsed (and expanded) normally.
                    Some(p) if !b[i + 1..from + p].iter().any(|c| b"$'\"\\`".contains(c)) => {
                        out.push(Part::Glob(s[i..from + p + 1].to_string()));
                        i = from + p + 1;
                    }
                    _ => {
                        push_lit(&mut out, "[");
                        i += 1;
                    }
                }
            }
            _ => {
                let c = char_at(s, i);
                push_lit(&mut out, c);
                i += c.len();
            }
        }
    }
    Ok(out)
}

/// Inside double quotes: `\` escapes only `$ \` " \\` and newline.
fn dq(s: &str, at: usize) -> R<Vec<Part>> {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        match b[i] {
            b'\\' if b.get(i + 1) == Some(&b'\n') => i += 2,
            b'\\' if matches!(b.get(i + 1), Some(b'$' | b'`' | b'"' | b'\\')) => {
                push_lit(&mut out, &s[i + 1..i + 2]);
                i += 2;
            }
            b'$' => i = dollar(s, i, at, &mut out)?,
            b'`' => return Err(Fail::Fb(Reason::Arith)),
            _ => {
                let c = char_at(s, i);
                push_lit(&mut out, c);
                i += c.len();
            }
        }
    }
    Ok(out)
}

/// At `$` (index `i` of `s`, which starts at line byte `at`): pushes one part, returns the next index.
fn dollar(s: &str, i: usize, at: usize, out: &mut Vec<Part>) -> R<usize> {
    let b = s.as_bytes();
    let unterminated = |_| err(at + i, "unterminated $");
    match b.get(i + 1).copied() {
        Some(b'(') if b.get(i + 2) == Some(&b'(') => Err(Fail::Fb(Reason::Arith)),
        Some(b'(') => {
            let end =
                lex::scan_nested(b, i + 2, b'(', b')', lex::Open::Subst).or_else(unterminated)?;
            out.push(Part::Subst(parse_at(&s[i + 2..end - 1], at + i + 2)?));
            Ok(end)
        }
        Some(b'{') => {
            let end =
                lex::scan_nested(b, i + 2, b'{', b'}', lex::Open::Brace).or_else(unterminated)?;
            let inner = &s[i + 2..end - 1];
            let (name, rest) = match inner.find(":-") {
                Some(p) => (&inner[..p], Some(&inner[p + 2..])),
                None => (inner, None),
            };
            let digits = !name.is_empty() && name.bytes().all(|c| c.is_ascii_digit());
            match rest {
                None if is_name(name) => out.push(Part::Var(name.to_string())),
                None if digits && name.len() == 1 => {
                    out.push(Part::Special(name.as_bytes()[0] as char))
                }
                Some(r) if is_name(name) || digits => {
                    let w = Word(parts(r, at + i + 2 + name.len() + 2, Ctx::Brace)?);
                    out.push(Part::VarDefault(name.to_string(), w));
                }
                _ => return Err(Fail::Fb(Reason::Param)),
            }
            Ok(end)
        }
        Some(c @ (b'?' | b'#' | b'@' | b'$' | b'0'..=b'9')) => {
            out.push(Part::Special(c as char));
            Ok(i + 2)
        }
        Some(b'*' | b'!' | b'-' | b'\'' | b'"') => Err(Fail::Fb(Reason::Param)),
        Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
            let n = b[i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
                .count();
            out.push(Part::Var(s[i + 1..i + 1 + n].to_string()));
            Ok(i + 1 + n)
        }
        _ => {
            push_lit(out, "$");
            Ok(i + 1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Part::*;

    fn lit(s: &str) -> Word {
        Word(vec![Lit(s.into())])
    }
    fn cmd(words: &[&str]) -> Command {
        Command {
            assigns: vec![],
            words: words.iter().map(|w| lit(w)).collect(),
            redirs: vec![],
        }
    }
    fn pl(words: &[&str]) -> Pipeline {
        Pipeline(vec![cmd(words)])
    }
    fn native(s: &str) -> List {
        match parse_line(s) {
            Ok(Line::Native(l)) => l,
            other => panic!("{s}: {other:?}"),
        }
    }
    fn one(s: &str) -> Command {
        native(s).0.remove(0).0.first.0.remove(0)
    }
    fn words(s: &str) -> Vec<Word> {
        one(s).words
    }
    fn fb(s: &str) -> Reason {
        match parse_line(s) {
            Ok(Line::Fallback { text, reason }) if text == s => reason,
            other => panic!("{s}: {other:?}"),
        }
    }

    #[test]
    fn parse_simple() {
        assert_eq!(one("ls -la"), cmd(&["ls", "-la"]));
        assert_eq!(parse_line("  # only a comment"), Ok(Line::Empty));
        assert_eq!(parse_line(""), Ok(Line::Empty));
    }

    #[test]
    fn parse_lists() {
        let l = native("a | b && c || d; e &");
        let ao = AndOr {
            first: Pipeline(vec![cmd(&["a"]), cmd(&["b"])]),
            rest: vec![(Op::And, pl(&["c"])), (Op::Or, pl(&["d"]))],
        };
        assert_eq!(
            l.0,
            vec![
                (ao, Sep::Seq),
                (
                    AndOr {
                        first: pl(&["e"]),
                        rest: vec![]
                    },
                    Sep::Bg
                )
            ]
        );
        assert_eq!(native("a |\nb").0[0].0.first.0.len(), 2);
        assert_eq!(native("a\nb").0.len(), 2);
    }

    #[test]
    fn parse_assigns() {
        let c = one(r#"FOO=1 BAR="x y" cmd arg"#);
        assert_eq!(
            c.assigns,
            vec![
                ("FOO".into(), lit("1")),
                ("BAR".into(), Word(vec![Dq(vec![Lit("x y".into())])]))
            ]
        );
        assert_eq!(c.words, vec![lit("cmd"), lit("arg")]);
        let c = one("FOO=1");
        assert_eq!((c.assigns.len(), c.words.len()), (1, 0));
        assert_eq!(
            one("A=~/x").assigns[0].1,
            Word(vec![Tilde, Lit("/x".into())])
        );
        assert_eq!(one("A=").assigns[0].1, Word(vec![]));
        assert_eq!(words("echo A=1"), vec![lit("echo"), lit("A=1")]);
    }

    #[test]
    fn parse_redirects() {
        let c = one("cmd > out 2>&1 < in 2>> log");
        assert_eq!(c.words, vec![lit("cmd")]);
        assert_eq!(
            c.redirs,
            vec![
                Redirect::Out(lit("out")),
                Redirect::ErrToOut,
                Redirect::In(lit("in")),
                Redirect::ErrAppend(lit("log"))
            ]
        );
        assert_eq!(one(">>f").redirs, vec![Redirect::Append(lit("f"))]);
        assert_eq!(one("a 2>e").redirs, vec![Redirect::Err(lit("e"))]);
    }

    #[test]
    fn parse_quotes_and_params() {
        let w = words(r#"echo 'a b' "c $X ${Y:-d e}" \$Z"#);
        assert_eq!(w[1], Word(vec![Quoted("a b".into())]));
        assert_eq!(
            w[2],
            Word(vec![Dq(vec![
                Lit("c ".into()),
                Var("X".into()),
                Lit(" ".into()),
                VarDefault("Y".into(), lit("d e"))
            ])])
        );
        assert_eq!(w[3], lit("$Z"));
        assert_eq!(
            words("echo ${A}$B_c")[1],
            Word(vec![Var("A".into()), Var("B_c".into())])
        );
        assert_eq!(
            words("echo ${1:-x}")[1],
            Word(vec![VarDefault("1".into(), lit("x"))])
        );
        assert_eq!(words("echo $ a$")[1], lit("$"));
        assert_eq!(
            words(r#"echo "a\"b\n""#)[1],
            Word(vec![Dq(vec![Lit("a\"b\\n".into())])])
        );
    }

    #[test]
    fn parse_subst() {
        let w = words("echo $(git branch --show-current)");
        assert_eq!(
            w[1],
            Word(vec![Subst(List(vec![(
                AndOr {
                    first: pl(&["git", "branch", "--show-current"]),
                    rest: vec![]
                },
                Sep::Seq
            )]))])
        );
        let w = words(r#"echo "$(a "b c")""#);
        let inner = Command {
            assigns: vec![],
            words: vec![lit("a"), Word(vec![Dq(vec![Lit("b c".into())])])],
            redirs: vec![],
        };
        let list = List(vec![(
            AndOr {
                first: Pipeline(vec![inner]),
                rest: vec![],
            },
            Sep::Seq,
        )]);
        assert_eq!(w[1], Word(vec![Dq(vec![Subst(list)])]));
        assert_eq!(fb("echo $(for x in a; do y; done)"), Reason::Keyword);
        assert_eq!(parse_line("echo $(| x)").unwrap_err().pos, 7);
        let sub = words("echo $(a # it's )\n)").remove(1);
        assert_eq!(
            sub,
            Word(vec![Subst(List(vec![(
                AndOr {
                    first: pl(&["a"]),
                    rest: vec![]
                },
                Sep::Seq
            )]))])
        );
        assert!(!incomplete("echo $(a # it's\n)"));
    }

    #[test]
    fn parse_tilde_glob_comment_special() {
        assert_eq!(
            &words("echo ~ ~/x a~b")[1..],
            &[
                Word(vec![Tilde]),
                Word(vec![Tilde, Lit("/x".into())]),
                lit("a~b")
            ]
        );
        assert_eq!(
            &words("ls *.rs src/?.rs [ab]*")[1..],
            &[
                Word(vec![Glob("*".into()), Lit(".rs".into())]),
                Word(vec![
                    Lit("src/".into()),
                    Glob("?".into()),
                    Lit(".rs".into())
                ]),
                Word(vec![Glob("[ab]".into()), Glob("*".into())])
            ]
        );
        // `$` inside `[…]` is expanded first: no bracket glob swallows it.
        assert_eq!(
            words("echo [$FOO]")[1..],
            [Word(vec![
                Lit("[".into()),
                Var("FOO".into()),
                Lit("]".into())
            ])]
        );
        assert_eq!(
            words(r"echo \* '*' [x")[1..],
            [lit("*"), Word(vec![Quoted("*".into())]), lit("[x")]
        );
        assert_eq!(words("echo a#b # c"), vec![lit("echo"), lit("a#b")]);
        let sp: Vec<Word> = "?#@1$".chars().map(|c| Word(vec![Special(c)])).collect();
        assert_eq!(words("echo $? $# $@ $1 $$")[1..], sp);
    }

    #[test]
    fn parse_incomplete() {
        for s in [
            "a |",
            "a &&",
            "a ||\n",
            "echo \"open",
            "for f in *; do",
            "cat <<EOF\nx",
            "echo a\\",
            "echo $(a",
            "if a; then",
        ] {
            assert!(incomplete(s), "{s}");
        }
        for s in [
            "a",
            "for f in *; do x; done",
            "cat <<EOF\nx\nEOF",
            "echo \"a\nb\"",
            "a &",
            "echo '|'",
            "",
        ] {
            assert!(!incomplete(s), "{s}");
        }
    }

    #[test]
    fn parse_fallback_rows() {
        use Reason::*;
        assert_eq!(fb("for f in *; do"), Keyword);
        assert_eq!(fb("for f in *; do echo $f; done"), Keyword);
        assert_eq!(fb("cat <<EOF\nx\nEOF"), Heredoc);
        assert_eq!(fb("cat <<EOF\nx"), Heredoc);
        assert_eq!(fb("echo hi >&2"), Redirect);
        let rows = [
            ("for f in *.md; do wc -l $f; done", Keyword),
            ("[[ -f x ]] && echo y", Group),
            ("(cd /tmp && ls)", Subshell),
            ("cat <<EOF", Heredoc),
            ("echo `date` $((1+2))", Arith),
            ("echo $((1+2))", Arith),
            ("echo \"`date`\"", Arith),
            ("echo ${x#*/} ${#x} ${x:+y}", Param),
            ("echo ${#x}", Param),
            ("echo ${x:+y}", Param),
            ("echo $* $!", Param),
            ("echo $'a\\n'", Param),
            ("echo $\"a\"", Param),
            ("echo hi >&2", Redirect),
            ("set -e", ShBuiltin),
        ];
        for (s, r) in rows {
            assert_eq!(fb(s), r, "{s}");
        }
        assert!(matches!(parse_line(r#"echo "if""#), Ok(Line::Native(_))));
        assert!(matches!(parse_line("echo for"), Ok(Line::Native(_))));
    }

    #[test]
    fn parse_errors() {
        let e = |s: &str| parse_line(s).unwrap_err();
        assert_eq!(e("| x").pos, 0);
        assert_eq!(
            e("a ;; b"),
            ParseError {
                pos: 2,
                msg: "unexpected `;;`".into()
            }
        );
        assert_eq!(e("a && && b").pos, 5);
        assert_eq!(e("a &&").pos, 4);
        assert_eq!(e("a >").pos, 3);
        assert_eq!(e("a > | b").pos, 4);
        assert_eq!(e("a )").pos, 2);
        assert_eq!(e("echo \"x").pos, 7);
    }

    /// Tiny LCG; fixed seed so failures reproduce.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % n
        }
    }

    #[test]
    fn parse_lex_property() {
        const VOCAB: &[&str] = &[
            "ls",
            "-la",
            "|",
            "&&",
            "||",
            ";",
            "&",
            ">",
            ">>",
            "<",
            "2>",
            "2>&1",
            "'a b'",
            "\"x $Y\"",
            "$X",
            "${Z:-d e}",
            "$(git st)",
            "~/x",
            "*.rs",
            "[ab]",
            "#c",
            "\\$",
            "A=1",
            "é",
            "\"",
            "'",
            "$(",
            "\\",
            "\n",
            "\t",
            "<<E",
            "E",
        ];
        let mut g = Lcg(42);
        for _ in 0..200 {
            let n = 1 + g.next(8);
            let line: String = (0..n)
                .map(|_| VOCAB[g.next(VOCAB.len())])
                .collect::<Vec<_>>()
                .join(if g.next(3) == 0 { "" } else { " " });
            let _ = parse_line(&line);
            let _ = incomplete(&line);
            let toks = lex::lex(&line).toks;
            let mut prev = 0;
            for t in &toks {
                assert!(t.start >= prev && t.end > t.start, "{line:?} {toks:?}");
                let gap = line[prev..t.start].replace("\\\n", "");
                assert!(
                    gap.chars().all(|c| c == ' ' || c == '\t'),
                    "{line:?} gap {gap:?}"
                );
                prev = t.end;
            }
            let gap = line[prev..].replace("\\\n", "");
            assert!(
                gap.chars().all(|c| c == ' ' || c == '\t'),
                "{line:?} tail {gap:?}"
            );
        }
    }
}
