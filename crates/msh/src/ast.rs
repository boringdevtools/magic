//! Syntax tree of the native grammar (shell-3-plan.md).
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
pub enum Line {
    Native(List),
    Fallback { text: String, reason: Reason },
    Empty,
}
pub enum Sep {
    Seq,
    Bg,
}
pub enum Op {
    And,
    Or,
}
pub struct List(pub Vec<(AndOr, Sep)>);
pub struct AndOr {
    pub first: Pipeline,
    pub rest: Vec<(Op, Pipeline)>,
}
pub struct Pipeline(pub Vec<Command>);
pub struct Command {
    pub assigns: Vec<(String, Word)>,
    pub words: Vec<Word>,
    pub redirs: Vec<Redirect>,
}
pub struct Word(pub Vec<Part>);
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
pub enum Redirect {
    Out(Word),
    Append(Word),
    In(Word),
    Err(Word),
    ErrAppend(Word),
    ErrToOut,
}
