use crate::ast::{List, Word};
use crate::config::Vars;
use std::borrow::Cow;
use std::collections::BTreeMap;

pub struct Error(pub String);

pub trait Subst {
    fn run(&mut self, list: &List) -> Result<String, Error>;
}

pub fn alias_text<'a>(_line: &'a str, _aliases: &BTreeMap<String, String>) -> Cow<'a, str> {
    unimplemented!("T4")
}

pub fn words(_ws: &[Word], _sh: &Vars, _sub: &mut dyn Subst) -> Result<Vec<String>, Error> {
    unimplemented!("T4")
}
