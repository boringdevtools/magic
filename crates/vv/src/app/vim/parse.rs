//! Pending keys -> command. Pure.

use super::motion::{self, Motion, Object};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mv {
    To(Motion),
    /// `;`, or `,` with `true`.
    Again(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Move(Mv),
    /// Text object, `true` = `a`.
    Obj(Object, bool),
    /// Doubled operator.
    Lines,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Move(Mv),
    Op(char, What),
    /// Visual mode only.
    Obj(Object, bool),
    Replace(char),
    G(char),
    Bracket(char, char),
    /// `gcc`, or `gc` in visual mode.
    Comment,
    /// `zz zt zb`.
    Z(char),
    Key(char),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parsed {
    pub count: Option<usize>,
    pub action: Action,
    /// `"+` / `"*`: use the system clipboard.
    pub clip: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parse {
    More,
    Bad,
    Done(Parsed),
}

pub const MAX_COUNT: usize = 100_000;

type Keys<'a> = std::iter::Peekable<std::str::Chars<'a>>;

fn count(k: &mut Keys) -> Option<usize> {
    let mut n = None;
    while let Some(d) = k.peek().and_then(|c| c.to_digit(10)) {
        if n.is_none() && d == 0 {
            break;
        }
        n = Some((n.unwrap_or(0) * 10 + d as usize).min(MAX_COUNT));
        k.next();
    }
    n
}

pub fn parse(keys: &str, visual: bool) -> Parse {
    let mut k = keys.chars().peekable();
    let mut first = count(&mut k);
    let mut clip = false;
    if k.peek() == Some(&'"') {
        k.next();
        match k.next() {
            None => return Parse::More,
            Some('+' | '*') => clip = true,
            Some(_) => return Parse::Bad,
        }
        if let Some(n) = count(&mut k) {
            first = Some(first.unwrap_or(1).saturating_mul(n).min(MAX_COUNT));
        }
    }
    let mut total = first;
    let action = (|| {
        let c = k.next()?;
        if !visual && "dcy<>".contains(c) {
            let second = count(&mut k);
            if second.is_some() {
                let n = first.unwrap_or(1).saturating_mul(second.unwrap_or(1));
                total = Some(n.min(MAX_COUNT));
            }
            let c2 = k.next()?;
            if c2 == c {
                return Some(Some(Action::Op(c, What::Lines)));
            }
            if c2 == 'i' || c2 == 'a' {
                let obj = Object::from_key(k.next()?);
                return Some(obj.map(|o| Action::Op(c, What::Obj(o, c2 == 'a'))));
            }
            return Some(match motion(c2, &mut k)? {
                Some(Action::Move(m)) => Some(Action::Op(c, What::Move(m))),
                _ => None,
            });
        }
        if visual && (c == 'i' || c == 'a') {
            let obj = Object::from_key(k.next()?);
            return Some(obj.map(|o| Action::Obj(o, c == 'a')));
        }
        if c == 'g' && k.peek() == Some(&'c') {
            k.next();
            if !visual && k.next()? != 'c' {
                return Some(None);
            }
            return Some(Some(Action::Comment));
        }
        match c {
            'z' => Some(Some(Action::Z(k.next()?))),
            'r' if !visual => Some(Some(Action::Replace(k.next()?))),
            ']' | '[' => Some(Some(Action::Bracket(c, k.next()?))),
            _ => motion(c, &mut k),
        }
    })();
    match action {
        None => Parse::More,
        Some(None) => Parse::Bad,
        Some(Some(action)) => Parse::Done(Parsed {
            count: total,
            action,
            clip,
        }),
    }
}

/// The motion starting with `c`, else `c` as a plain key; None = more keys needed.
fn motion(c: char, k: &mut Keys) -> Option<Option<Action>> {
    use Motion::*;
    let m = match c {
        'h' => Left,
        'l' => Right,
        'j' => Down,
        'k' => Up,
        'w' | 'W' => Word { big: c == 'W' },
        'b' | 'B' => Back { big: c == 'B' },
        'e' | 'E' => End { big: c == 'E' },
        '0' => LineStart,
        '^' => FirstNonBlank,
        '$' => LineEnd,
        'G' => DocEnd,
        '{' => ParaBack,
        '}' => ParaFwd,
        '%' => Percent,
        ';' | ',' => return Some(Some(Action::Move(Mv::Again(c == ',')))),
        'f' | 'F' | 't' | 'T' => Motion::Find(motion::Find {
            ch: k.next()?,
            back: c.is_uppercase(),
            till: c.eq_ignore_ascii_case(&'t'),
            repeat: false,
        }),
        'g' => match k.next()? {
            'g' => DocStart,
            other => return Some(Some(Action::G(other))),
        },
        _ => return Some(Some(Action::Key(c))),
    };
    Some(Some(Action::Move(Mv::To(m))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_multiply_and_zero_is_a_motion() {
        let down = What::Move(Mv::To(Motion::Word { big: false }));
        let done = |count, action| {
            let clip = false;
            Parse::Done(Parsed {
                count,
                action,
                clip,
            })
        };
        assert_eq!(parse("2d3w", false), done(Some(6), Action::Op('d', down)));
        assert_eq!(
            parse("10j", false),
            done(Some(10), Action::Move(Mv::To(Motion::Down)))
        );
        assert_eq!(
            parse("0", false),
            done(None, Action::Move(Mv::To(Motion::LineStart)))
        );
        assert_eq!(parse("d", false), Parse::More);
        assert_eq!(parse("di", false), Parse::More);
        assert_eq!(parse("dz", false), Parse::Bad);
        assert_eq!(parse("d", true), done(None, Action::Key('d')));
    }
}
