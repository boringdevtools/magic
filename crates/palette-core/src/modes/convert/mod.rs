//! Built-in mode `k` (convert) and its inline offers for the main search.
//!
//! Owner: T2.2 (docs/plans/palette-3-plan.md). Module list frozen after M0.

pub mod calc;
pub mod color;
pub mod text;
pub mod time;
pub mod units;

/// Registry constructor (signature frozen; body replaced by the owning task).
pub fn new(ctx: super::Ctx) -> Box<dyn super::Mode> {
    Box::new(super::Stub(ctx.meta))
}
