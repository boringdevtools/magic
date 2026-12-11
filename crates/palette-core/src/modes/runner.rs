//! Runner items: copy / run in terminal / run in background.
//!
//! Owner: T2.7 (docs/plans/palette-3-plan.md). Stub from M0.

/// Registry constructor (signature frozen; body replaced by the owning task).
pub fn new(ctx: super::Ctx) -> Box<dyn super::Mode> {
    Box::new(super::Stub(ctx.meta))
}
