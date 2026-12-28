//! Representation- and platform-agnostic Client Core for North over RAEP 3.0.
//!
//! This crate is the shared foundation for CLI, TUI, web, native, mobile, and
//! non-interactive consumers of a North instance. It contains no terminal,
//! TTY/PTY, widget, DOM, layout, input, theming, agent-loop, extension-specific,
//! or storage-backend logic.
//!
//! Responsibility boundaries:
//! - RAEP (`raep-client`) owns framing, negotiation, correlation, sequencing,
//!   confirmation windows, and carrier recovery.
//! - North domain (`north-domain`) and selection (`north-selection`) own wire
//!   identities, messages, activities, interactions, and binding-alias encoding.
//! - Norte core (`norte-core`, re-exported via `north-domain`) owns stream
//!   event folding (`StreamAccumulator`).
//! - This crate composes those contracts into session lifecycle, discovery
//!   catalog inspection, typed/raw invocation, explicit FIFO confirmation,
//!   bounded early-event preservation, bounded message assembly, and bounded
//!   execution/interaction tracking.
//!
//! Platform transport mirrors Norte's `norte-http` layout: [`ClientTransport`]
//! is the platform-neutral port, [`transports`] provides target-gated native
//! (`raep-net`) and browser (`raep-web`) adapters, and `--no-default-features`
//! keeps the crate transport-free for WASI, edge, mobile, or custom hosts.
//!
//! Authority always remains on the North host. Nothing in this crate grants
//! permissions, bypasses admission, or automatically resubmits indeterminate
//! effects.

mod assembly;
mod catalog;
mod clock;
mod config;
mod delivery;
mod errors;
mod pending;
mod port;
mod requests;
mod session;
pub mod transports;

pub use assembly::{AssembledMessage, MessageAssembler};
pub use catalog::InstanceCatalog;
pub use clock::{ClientClock, ClockError, FixedClock, SystemClock};
pub use config::{
    ClientConfig, DEFAULT_CONFIRM_WINDOW, DEFAULT_MAX_EARLY_BYTES, DEFAULT_MAX_EARLY_EVENTS,
    DEFAULT_MAX_RAW_INPUT_BYTES,
};
pub use delivery::{ConfirmToken, DeliveryItem, DeliveryRecovery, EventDelivery};
pub use errors::{AssemblyError, ClientCoreError, ProtocolRejection, RawInputError, TrackerError};
pub use pending::{
    ExecutionPhase, ExecutionTracker, PendingInteraction, TrackedExecution, TrackerLimits,
};
pub use port::{ClientTransport, TransportFuture};
pub use raep_client::{CancelSafeRead, Carrier, Handshake, Unanswered};
pub use requests::{RawInvocation, SubmissionRequest, TypedInvocation};
pub use session::NorthClient;
