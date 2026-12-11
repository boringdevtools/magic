use crate::complete::Complete;
use crate::history::History;
use crate::prompt::PromptText;
use crate::prompt::git::GitCounts;
use std::io;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

pub mod buffer;
pub mod menu;
pub mod render;
pub mod search;

pub enum Msg {
    Git { generation: u64, counts: GitCounts },
    Commands(Arc<Vec<String>>),
}

pub enum Read {
    Line(String),
    Eof,
    Interrupted,
}

pub struct ReadCx<'a> {
    pub prompt: &'a dyn Fn(u16) -> PromptText,
    pub history: &'a History,
    pub complete: &'a mut dyn Complete,
    pub rx: &'a Receiver<Msg>,
    pub generation: u64,
}

pub trait LineReader {
    fn read_line(&mut self, cx: &mut ReadCx<'_>) -> io::Result<Read>;
}
