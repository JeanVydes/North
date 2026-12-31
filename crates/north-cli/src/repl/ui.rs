//! Pure boxed rendering for North's official interactive REPL.
//!
//! No I/O or state mutation occurs during layout construction or rendering.

mod composer;
mod footer;
mod layout;
pub mod markdown;
mod message;
mod overlays;
mod paint;
mod reasoning;
mod tool;

pub use layout::{build_tree, render_state};
