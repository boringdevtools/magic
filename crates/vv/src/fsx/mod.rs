//! File tree and file ops (std only). Paths given to ops must stay under the root.

mod ops;
mod tree;

pub use ops::{copy, create, delete, rename};
pub use tree::{Row, Tree};
