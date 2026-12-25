#![allow(
    dead_code,
    reason = "shared test fixture used by several test binaries"
)]
#![allow(
    unused_imports,
    reason = "shared fixture re-exports are consumed by different test binaries"
)]
//! Minimal in-memory `ConversationStore` backend used only by North-side
//! contract tests. It implements the standard trait with ordinary
//! semantics so handler and adapter tests exercise the real contract
//! without any storage backend; production backends live outside North.

mod faults;
mod message;
mod store;

pub(crate) use faults::FaultControl;
pub(crate) use message::rich_message;
pub(crate) use store::FakeStore;
