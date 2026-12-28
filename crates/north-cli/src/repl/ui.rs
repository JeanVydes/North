//! Pure `terminalui`-based rendering for North's official interactive REPL.
//!
//! No I/O or state mutation occurs during tree construction or rendering.

mod composer;
mod footer;
mod layout;
mod message;
mod overlays;
mod reasoning;
mod tool;

pub use layout::{build_tree, render_state};
