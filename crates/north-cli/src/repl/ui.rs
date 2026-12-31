//! Pure boxed rendering for North's official interactive REPL.
//!
//! No I/O or state mutation occurs during layout construction or rendering.

mod composer;
mod footer;
mod hit;
mod layout;
pub mod markdown;
mod message;
mod overlays;
mod paint;
mod reasoning;
mod tabs;
mod tool;
mod transcript_view;

pub use hit::{ClickTarget, RowHit, UiHitMap};
pub use layout::{build_tree, render_state, render_state_interactive};
