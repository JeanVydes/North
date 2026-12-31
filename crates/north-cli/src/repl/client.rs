//! Single-owner RAEP client bridge for North's official REPL.
//!
//! Strictly owns one [`north_client::NorthClient`] over `NativeTransport::websocket`, offers
//! `StandardCapability::ContentTransfer`, defaults to
//! `NorthSessionTarget::AgentWorkspace(AgentWorkspaceScope::AllAuthorized)`,
//! applies events locally before `confirm_processed` and `acknowledge`, and
//! never auto-resubmits indeterminate effects.

mod agent_loop;
mod attachments;
mod catalog;
mod compaction;
mod connection;
mod conversations;
mod observe;
mod shell;
mod wire;
mod wire_events;

pub use agent_loop::SubmitReceipt;
pub use connection::{ReplClient, ReplClientError, connect_and_attach};
pub use observe::apply_observe_page;
pub use wire::CatalogWireResponse;
pub use wire_events::{CompactionResult, ObservePageWire, RunOutcomeWire, ShellQueryResponse};
