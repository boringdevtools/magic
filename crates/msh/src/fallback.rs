//! `reason(tokens) -> Option<Reason>`, reserved-word depth, here-doc tracking (T3).
//! Token-level rules of the fallback table; `$((`, backquote and `${…}` forms are found by the word
//! parser (`parse.rs`), since they live inside words.
use crate::ast::Reason;
use crate::lex::{Kind, Tok};

const KEYWORDS: [&str; 14] = [
    "if", "then", "elif", "else", "fi", "case", "esac", "for", "select", "while", "until", "do",
    "done", "function",
];
const SH_BUILTINS: [&str; 9] = [
    "set", "shift", "local", "return", "trap", "read", "eval", "exec", "wait",
];

#[derive(Debug, PartialEq, Default)]
pub struct Scan {
    /// First fallback reason, left to right.
    pub reason: Option<Reason>,
    /// Openers (`if case for select while until {` at command position, `(`) not yet closed.
    pub depth: usize,
}

fn is_assign(w: &str) -> bool {
    let Some((name, _)) = w.split_once('=') else {
        return false;
    };
    let mut cs = name.chars();
    cs.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Native redirect operators; any other redirect-like op falls back.
fn native_op(op: &str) -> bool {
    matches!(
        op,
        "&&" | "||" | "|" | ";" | ";;" | "&" | ")" | ">" | ">>" | "<" | "2>" | "2>>" | "2>&1"
    )
}

pub fn scan(src: &str, toks: &[Tok]) -> Scan {
    let mut out = Scan::default();
    let mut stack: Vec<u8> = Vec::new();
    let (mut cmd_pos, mut target) = (true, false);
    let hit = |out: &mut Scan, r: Reason| {
        out.reason.get_or_insert(r);
    };
    let toks: Vec<&Tok> = toks
        .iter()
        .filter(|t| !matches!(t.kind, Kind::Comment | Kind::Body))
        .collect();
    for (k, t) in toks.iter().enumerate() {
        let text = t.text(src);
        match t.kind {
            Kind::Word if target => target = false,
            Kind::Word if cmd_pos && !is_assign(text) => {
                match text {
                    "{" | "}" | "[[" | "!" => hit(&mut out, Reason::Group),
                    w if KEYWORDS.contains(&w) => hit(&mut out, Reason::Keyword),
                    w if SH_BUILTINS.contains(&w) => hit(&mut out, Reason::ShBuiltin),
                    "export" if toks.get(k + 1).is_some_and(|n| n.text(src) == "-f") => {
                        hit(&mut out, Reason::ShBuiltin)
                    }
                    _ => {}
                }
                match text {
                    "if" | "case" | "for" | "select" | "while" | "until" | "{" => stack.push(b'k'),
                    "fi" | "esac" | "done" | "}" => {
                        stack.pop();
                    }
                    _ => {}
                }
                cmd_pos = matches!(
                    text,
                    "if" | "then" | "elif" | "else" | "do" | "while" | "until" | "!" | "{"
                );
            }
            Kind::Word if cmd_pos => {} // assignment prefix: the next word is still the command
            Kind::Word => cmd_pos = false,
            Kind::Newline => cmd_pos = true,
            Kind::Op => {
                let prev = k.checked_sub(1).map(|p| toks[p]);
                match text {
                    "(" => {
                        let pw = prev.filter(|p| p.kind == Kind::Word);
                        let fn_def =
                            pw.is_some() && toks.get(k + 1).is_some_and(|n| n.text(src) == ")");
                        if cmd_pos || fn_def {
                            stack.push(b'(');
                        }
                        if pw.is_some_and(|p| p.end == t.start && p.text(src).ends_with('=')) {
                            hit(&mut out, Reason::Redirect);
                        } else if fn_def {
                            hit(&mut out, Reason::Group);
                        } else {
                            hit(&mut out, Reason::Subshell);
                        }
                    }
                    ")" => {
                        if stack.last() == Some(&b'(') {
                            stack.pop();
                        }
                    }
                    o if o.ends_with("<<") || o.ends_with("<<-") || o.ends_with("<<<") => {
                        hit(&mut out, Reason::Heredoc)
                    }
                    o if !native_op(o) => hit(&mut out, Reason::Redirect),
                    _ => {}
                }
                target = matches!(
                    text.trim_start_matches(|c: char| c.is_ascii_digit()),
                    ">" | ">>" | "<"
                ) || text.contains("<<");
                if !text.contains(['<', '>']) {
                    cmd_pos = true;
                }
            }
            Kind::Comment | Kind::Body => {}
        }
    }
    out.depth = stack.len();
    out
}

pub fn reason(src: &str, toks: &[Tok]) -> Option<Reason> {
    scan(src, toks).reason
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lex::lex;

    fn r(src: &str) -> Option<Reason> {
        reason(src, &lex(src).toks)
    }

    #[test]
    fn fallback_table() {
        use Reason::*;
        let rows = [
            ("for f in *.md; do wc -l $f; done", Some(Keyword)),
            ("while true; do x; done", Some(Keyword)),
            ("function f { x; }", Some(Keyword)),
            ("[[ -f x ]] && echo y", Some(Group)),
            ("{ a; b; }", Some(Group)),
            ("! false", Some(Group)),
            ("f() { x; }", Some(Group)),
            ("(cd /tmp && ls)", Some(Subshell)),
            ("((i++))", Some(Subshell)),
            ("cat <<EOF", Some(Heredoc)),
            ("cat <<-EOF", Some(Heredoc)),
            ("cat <<< hi", Some(Heredoc)),
            ("echo hi >&2", Some(Redirect)),
            ("diff <(a) <(b)", Some(Redirect)),
            ("tee >(x)", Some(Redirect)),
            ("a &> f", Some(Redirect)),
            ("a 1> f", Some(Redirect)),
            ("a 0< f", Some(Redirect)),
            ("a |& b", Some(Redirect)),
            ("a=(1 2)", Some(Redirect)),
            ("set -e", Some(ShBuiltin)),
            ("x && read y", Some(ShBuiltin)),
            ("export -f f", Some(ShBuiltin)),
            ("A=1 set -e", Some(ShBuiltin)),
            ("A=1 {", Some(Group)),
            ("A=1 for x in a", Some(Keyword)),
            ("echo for if", None),
            ("echo \"if\"", None),
            ("FOO=1 cmd > out 2>&1 < in 2>> log", None),
            ("export A=1", None),
            ("echo x > if", None),
        ];
        for (src, want) in rows {
            assert_eq!(r(src), want, "{src}");
        }
    }

    #[test]
    fn fallback_depth() {
        let d = |s: &str| scan(s, &lex(s).toks).depth;
        assert_eq!(d("for f in *; do"), 1);
        assert_eq!(d("for f in *; do x; done"), 0);
        assert_eq!(d("if a; then if b; then c; fi"), 1);
        assert_eq!(d("case x in a) y;; esac"), 0);
        assert_eq!(d("case x in a) y;;"), 1);
        assert_eq!(d("(a"), 1);
        assert_eq!(d("{ a;"), 1);
        assert_eq!(d("echo done fi"), 0);
        assert_eq!(d("A=1 if x; then"), 1);
        assert_eq!(d("echo ("), 0);
    }
}
