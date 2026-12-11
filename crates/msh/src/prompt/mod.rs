pub mod ctx;
pub mod git;

pub struct PromptText {
    pub lines: Vec<String>,
    pub width_last: u16,
}

pub struct PromptState;
pub struct PromptCfg;

pub fn render(_state: &PromptState, _cfg: &PromptCfg, _width: u16) -> PromptText {
    unimplemented!("T7")
}
