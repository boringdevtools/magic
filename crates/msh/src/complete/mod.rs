pub mod cobra;
pub mod sources;

pub struct Candidates;

pub trait Complete {
    fn complete(&mut self, text: &str, cursor: usize) -> Candidates;
}
