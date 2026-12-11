use crate::ast::Line;

pub struct ParseError {
    pub pos: usize,
    pub msg: String,
}

pub fn parse_line(_text: &str) -> Result<Line, ParseError> {
    unimplemented!("T3")
}

/// True when Enter must continue the buffer (open quote, trailing `\`, `|`, `&&`, open reserved word, here-doc).
pub fn incomplete(_text: &str) -> bool {
    unimplemented!("T3")
}
