//! Syntax tree of the native grammar (shell-3-plan.md).
#[derive(Debug, PartialEq)]
pub enum Reason {
    Keyword,
    Group,
    Subshell,
    Heredoc,
    Arith,
    Param,
    Redirect,
    ShBuiltin,
}
#[derive(Debug, PartialEq)]
pub enum Line {
    Native(List),
    Fallback { text: String, reason: Reason },
    Empty,
}
#[derive(Debug, PartialEq)]
pub enum Sep {
    Seq,
    Bg,
}
#[derive(Debug, PartialEq)]
pub enum Op {
    And,
    Or,
}
#[derive(Debug, PartialEq)]
pub struct List(pub Vec<(AndOr, Sep)>);
#[derive(Debug, PartialEq)]
pub struct AndOr {
    pub first: Pipeline,
    pub rest: Vec<(Op, Pipeline)>,
}
#[derive(Debug, PartialEq)]
pub struct Pipeline(pub Vec<Command>);
#[derive(Debug, PartialEq)]
pub struct Command {
    pub assigns: Vec<(String, Word)>,
    pub words: Vec<Word>,
    pub redirs: Vec<Redirect>,
}
#[derive(Debug, PartialEq)]
pub struct Word(pub Vec<Part>);
#[derive(Debug, PartialEq)]
pub enum Part {
    Lit(String),
    Quoted(String), // single quotes
    Dq(Vec<Part>),
    Var(String),
    VarDefault(String, Word),
    Special(char), // ? # @ $ 0-9
    Subst(List),
    Tilde,
    Glob(String),
}
#[derive(Debug, PartialEq)]
pub enum Redirect {
    Out(Word),
    Append(Word),
    In(Word),
    Err(Word),
    ErrAppend(Word),
    ErrToOut,
}
