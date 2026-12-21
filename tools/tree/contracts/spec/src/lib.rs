//! What crates/mst/specs and crates/repo/specs say, as functions that run. They have the specs' names, and share no code with
//! `mst` and `repo`. The files next to this folder check the contracts with them at each call.
//!
//! A clause that speaks of any store, tree or map is checked with the ones at hand: the store is `World`'s, and the tree is the
//! one that the argument stands for in it. The specs make that the only one.
mod check;
mod edits;
mod memory;
mod model;
mod repo;
mod tree;
mod walk;

pub use check::*;
pub use edits::*;
pub use memory::*;
pub use model::*;
pub use repo::*;
pub use tree::*;
pub use walk::*;
