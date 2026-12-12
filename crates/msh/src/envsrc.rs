//! `parse(text) -> Result<Vec<EnvOp>, (line, msg)>` for `source` and ee/eee output (T4).
//! Subset only (shell-3-plan.md "source env subset"); values are native `Word`s, expanded by the
//! caller at apply time with `expand::word_str` so `export B=$A` sees an `A` set earlier in the file.
use crate::ast::{Part, Word};

pub enum EnvOp {
    Set(String, Word),
    /// `export K`: keep the current value (error-free when unset).
    Export(String),
    Unset(Vec<String>),
    Cd(Word),
    Alias(String, Word),
    Source(Word),
}

fn is_name(k: &str) -> bool {
    !k.is_empty()
        && !k.starts_with(|c: char| c.is_ascii_digit())
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn push_lit(parts: &mut Vec<Part>, c: char) {
    if let Some(Part::Lit(s)) = parts.last_mut() {
        s.push(c);
    } else {
        parts.push(Part::Lit(c.to_string()));
    }
}

/// `$NAME`, `${NAME}`, `${NAME:-w}` at `cs[i] == '$'`. Returns the part and the next index.
/// `None` = not a variable (literal `$`); `Err` = unsupported (`$(`).
fn dollar(cs: &[char], i: usize, in_dq: bool) -> Result<Option<(Part, usize)>, ()> {
    match cs.get(i + 1) {
        Some('(') => Err(()),
        Some('{') => {
            let mut depth = 1;
            let mut j = i + 2;
            while j < cs.len() && depth > 0 {
                match cs[j] {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ => {}
                }
                j += 1;
            }
            if depth > 0 {
                return Err(());
            }
            let inner: String = cs[i + 2..j - 1].iter().collect();
            let (name, def) = match inner.split_once(":-") {
                Some((n, d)) => (n.to_string(), Some(d.to_string())),
                None => (inner, None),
            };
            if !is_name(&name) {
                return Err(());
            }
            Ok(Some(match def {
                None => (Part::Var(name), j),
                Some(d) => {
                    let chars: Vec<char> = d.chars().collect();
                    let w = scan_parts(&chars, in_dq, &mut 0, false)?;
                    (Part::VarDefault(name, Word(w)), j)
                }
            }))
        }
        Some(c) if c.is_ascii_alphabetic() || *c == '_' => {
            let mut j = i + 1;
            while j < cs.len() && (cs[j].is_ascii_alphanumeric() || cs[j] == '_') {
                j += 1;
            }
            Ok(Some((Part::Var(cs[i + 1..j].iter().collect()), j)))
        }
        Some('?') => Ok(Some((Part::Special('?'), i + 2))),
        _ => Ok(None),
    }
}

/// Parts of one word from `cs[*i..]`; stops at unquoted whitespace when `stop_ws`.
fn scan_parts(cs: &[char], dq: bool, i: &mut usize, stop_ws: bool) -> Result<Vec<Part>, ()> {
    let mut parts: Vec<Part> = Vec::new();
    while *i < cs.len() {
        let c = cs[*i];
        if stop_ws && !dq && c.is_whitespace() {
            break;
        }
        match c {
            '\'' if !dq => {
                let end = cs[*i + 1..].iter().position(|&x| x == '\'').ok_or(())?;
                parts.push(Part::Quoted(cs[*i + 1..*i + 1 + end].iter().collect()));
                *i += end + 2;
            }
            '"' if !dq => {
                *i += 1;
                let mut inner = Vec::new();
                let mut closed = false;
                while *i < cs.len() {
                    match cs[*i] {
                        '"' => {
                            *i += 1;
                            closed = true;
                            break;
                        }
                        '\\' if matches!(cs.get(*i + 1), Some('"' | '\\' | '$' | '`')) => {
                            push_lit(&mut inner, cs[*i + 1]);
                            *i += 2;
                        }
                        '`' => return Err(()),
                        '$' => match dollar(cs, *i, true)? {
                            Some((p, n)) => {
                                inner.push(p);
                                *i = n;
                            }
                            None => {
                                push_lit(&mut inner, '$');
                                *i += 1;
                            }
                        },
                        ch => {
                            push_lit(&mut inner, ch);
                            *i += 1;
                        }
                    }
                }
                if !closed {
                    return Err(());
                }
                parts.push(Part::Dq(inner));
            }
            '\\' if !dq => {
                let n = *cs.get(*i + 1).ok_or(())?;
                push_lit(&mut parts, n);
                *i += 2;
            }
            '`' | ';' | '|' | '&' | '<' | '>' | '(' | ')' if !dq => return Err(()),
            '$' => match dollar(cs, *i, dq)? {
                Some((p, n)) => {
                    parts.push(p);
                    *i = n;
                }
                None => {
                    push_lit(&mut parts, '$');
                    *i += 1;
                }
            },
            '~' if !dq
                && (parts.is_empty()
                    || matches!(parts.last(), Some(Part::Lit(s)) if s.ends_with('=')))
                && matches!(cs.get(*i + 1), None | Some('/')) =>
            {
                parts.push(Part::Tilde);
                *i += 1;
            }
            ch => {
                push_lit(&mut parts, ch);
                *i += 1;
            }
        }
    }
    Ok(parts)
}

/// A config text (`[env]`, `path`) as a word: no quote processing, `$VAR`/`${VAR:-x}` and a leading `~`.
pub fn text_word(text: &str) -> Result<Word, String> {
    let cs: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut parts = Vec::new();
    if cs.first() == Some(&'~') && matches!(cs.get(1), None | Some('/')) {
        parts.push(Part::Tilde);
        i = 1;
    }
    let rest = scan_parts(&cs, true, &mut i, false)
        .map_err(|()| format!("unsupported `$` syntax in {text:?}"))?;
    parts.extend(rest);
    Ok(Word(parts))
}

/// Variable names a word reads (for ordering `[env]` entries).
pub fn var_refs(w: &Word, out: &mut Vec<String>) {
    for p in &w.0 {
        match p {
            Part::Var(n) => out.push(n.clone()),
            Part::VarDefault(n, d) => {
                out.push(n.clone());
                var_refs(d, out);
            }
            Part::Dq(ps) => var_refs(&Word(ps.iter().map(clone_part).collect()), out),
            _ => {}
        }
    }
}

/// Words of one line; a `#` at a word start ends the line.
fn line_words(line: &str) -> Result<Vec<(String, Word)>, ()> {
    let cs: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    loop {
        while i < cs.len() && cs[i].is_whitespace() {
            i += 1;
        }
        if i >= cs.len() || cs[i] == '#' {
            return Ok(out);
        }
        let start = i;
        let parts = scan_parts(&cs, false, &mut i, true)?;
        out.push((cs[start..i].iter().collect(), Word(parts)));
    }
}

/// Raw text of the part before the first `=` in a word like `K=W`, and the value word.
fn split_assign(raw: &str, w: &Word) -> Option<(String, Word)> {
    let (k, _) = raw.split_once('=')?;
    if !is_name(k) {
        return None;
    }
    // the key is leading literal text in the first part
    let mut parts = w.0.clone_parts();
    match parts.first_mut() {
        Some(Part::Lit(s)) if s.starts_with(k) && s[k.len()..].starts_with('=') => {
            s.drain(..k.len() + 1);
            if s.is_empty() {
                parts.remove(0);
            }
            Some((k.to_string(), Word(parts)))
        }
        _ => None,
    }
}

trait ClonePartsExt {
    fn clone_parts(&self) -> Vec<Part>;
}
impl ClonePartsExt for Vec<Part> {
    fn clone_parts(&self) -> Vec<Part> {
        self.iter().map(clone_part).collect()
    }
}
fn clone_part(p: &Part) -> Part {
    match p {
        Part::Lit(s) => Part::Lit(s.clone()),
        Part::Quoted(s) => Part::Quoted(s.clone()),
        Part::Dq(v) => Part::Dq(v.clone_parts()),
        Part::Var(s) => Part::Var(s.clone()),
        Part::VarDefault(s, w) => Part::VarDefault(s.clone(), Word(w.0.clone_parts())),
        Part::Special(c) => Part::Special(*c),
        Part::Tilde => Part::Tilde,
        Part::Glob(s) => Part::Glob(s.clone()),
        Part::Subst(_) => unreachable!("envsrc never builds Subst"),
    }
}
fn clone_word(w: &Word) -> Word {
    Word(w.0.clone_parts())
}

/// Parse the whole text; the first line outside the subset fails everything.
pub fn parse(text: &str) -> Result<Vec<EnvOp>, (usize, String)> {
    let mut ops = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let n = n + 1;
        let first = line.split_whitespace().next().unwrap_or("");
        let bad = || (n, format!("not supported in msh: {first}"));
        let ws = line_words(line).map_err(|()| bad())?;
        let Some(((cmd, _), args)) = ws.split_first() else {
            continue;
        };
        let assign = |raw: &str, w: &Word| split_assign(raw, w);
        match cmd.as_str() {
            "export" => {
                if args.is_empty() {
                    return Err(bad());
                }
                for (raw, w) in args {
                    if let Some((k, v)) = assign(raw, w) {
                        ops.push(EnvOp::Set(k, v));
                    } else if is_name(raw) {
                        ops.push(EnvOp::Export(raw.clone()));
                    } else {
                        return Err(bad());
                    }
                }
            }
            "unset" if !args.is_empty() && args.iter().all(|(r, _)| is_name(r)) => {
                ops.push(EnvOp::Unset(args.iter().map(|(r, _)| r.clone()).collect()));
            }
            "cd" if args.len() == 1 => ops.push(EnvOp::Cd(clone_word(&args[0].1))),
            "alias" if args.len() == 1 => {
                let (name, v) = assign_loose(&args[0].0, &args[0].1).ok_or_else(bad)?;
                ops.push(EnvOp::Alias(name, v));
            }
            "source" | "." if args.len() == 1 => ops.push(EnvOp::Source(clone_word(&args[0].1))),
            _ => {
                // `K=W` alone (only the first word decides)
                if let Some((k, v)) = assign(cmd, &ws[0].1)
                    && args.is_empty()
                {
                    ops.push(EnvOp::Set(k, v));
                    continue;
                }
                return Err(bad());
            }
        }
    }
    Ok(ops)
}

/// `name=W` where name may be any alias name (not only identifiers).
fn assign_loose(raw: &str, w: &Word) -> Option<(String, Word)> {
    let (k, _) = raw.split_once('=')?;
    if k.is_empty()
        || !k
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.@%+-".contains(c))
    {
        return None;
    }
    let mut parts = w.0.clone_parts();
    match parts.first_mut() {
        Some(Part::Lit(s)) if s.starts_with(k) && s[k.len()..].starts_with('=') => {
            s.drain(..k.len() + 1);
            if s.is_empty() {
                parts.remove(0);
            }
            Some((k.to_string(), Word(parts)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Vars;
    use crate::expand::word_str;

    /// Apply Set/Unset ops and return the final map (cd/alias/source ignored here).
    fn run(text: &str, base: &[(&str, &str)]) -> Result<Vars, (usize, String)> {
        let mut v = Vars(
            base.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
        );
        for op in parse(text)? {
            match op {
                EnvOp::Set(k, w) => {
                    let s = word_str(&w, &v).map_err(|e| (0, e.0))?;
                    v.set(&k, &s);
                }
                EnvOp::Unset(ks) => ks.iter().for_each(|k| {
                    v.0.remove(k);
                }),
                _ => {}
            }
        }
        Ok(v)
    }

    #[test]
    fn export_forms() {
        let v = run(
            "export A='x y'\nexport B=\"q'q\"\nC=3\nexport D=~/x\nexport E=\"$HOME/y\"\n",
            &[("HOME", "/h")],
        )
        .unwrap();
        assert_eq!(v.get("A"), Some("x y"));
        assert_eq!(v.get("B"), Some("q'q"));
        assert_eq!(v.get("C"), Some("3"));
        assert_eq!(v.get("D"), Some("/h/x"));
        assert_eq!(v.get("E"), Some("/h/y"));
    }

    #[test]
    fn default_and_chain() {
        let v = run(
            "export A=${NOPE:-d e}\nexport B=$A-x\nexport F=\"${NOPE:-$A}!\"",
            &[],
        )
        .unwrap();
        assert_eq!(v.get("A"), Some("d e"));
        assert_eq!(v.get("B"), Some("d e-x"));
        assert_eq!(v.get("F"), Some("d e!"));
    }

    #[test]
    fn ee_style_unset_and_blank() {
        let v = run("# c\n\nexport A=1\nunset A B\n", &[("B", "2")]).unwrap();
        assert_eq!(v.get("A"), None);
        assert_eq!(v.get("B"), None);
    }

    #[test]
    fn export_existing() {
        let ops = parse("export K").unwrap();
        assert!(matches!(ops.as_slice(), [EnvOp::Export(k)] if k == "K"));
    }

    #[test]
    fn cd_alias_source() {
        let ops = parse("cd '/h/x y'\nalias gs='git status'\nalias ..=\"cd ..\"\nsource '/h/my envs/a'\\''b'\n. /x\n").unwrap();
        assert_eq!(ops.len(), 5);
        let v0 = Vars::default();
        assert!(matches!(&ops[0], EnvOp::Cd(w) if word_str(w, &v0).unwrap() == "/h/x y"));
        assert!(
            matches!(&ops[1], EnvOp::Alias(n, w) if n == "gs" && word_str(w, &v0).unwrap() == "git status")
        );
        assert!(matches!(&ops[2], EnvOp::Alias(n, _) if n == ".."));
        let v = Vars::default();
        let EnvOp::Source(w) = &ops[3] else { panic!() };
        assert_eq!(word_str(w, &v).unwrap(), "/h/my envs/a'b");
    }

    fn err(t: &str) -> (usize, String) {
        parse(t).err().unwrap()
    }

    #[test]
    fn errors_name_line_and_first_word() {
        assert_eq!(
            err("export C=$(id)"),
            (1, "not supported in msh: export".into())
        );
        assert_eq!(
            err("export A=1\necho 'x' >&2; false"),
            (2, "not supported in msh: echo".into())
        );
        assert_eq!(err("A=1 B=2").0, 1);
        assert!(parse("export A=`x`").is_err());
        assert!(parse("ls -l").is_err());
        assert!(parse("export A='open").is_err());
    }

    #[test]
    fn trailing_comment_and_empty_value() {
        let v = run("export A= # note\nexport B=''", &[]).unwrap();
        assert_eq!(v.get("A"), Some(""));
        assert_eq!(v.get("B"), Some(""));
    }
}
