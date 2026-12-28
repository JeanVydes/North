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
mod requests;
mod session;

#[cfg(feature = "net")]
pub mod transport;

pub use assembly::{AssembledMessage, MessageAssembler};
pub use catalog::InstanceCatalog;
#[cfg(not(target_arch = "wasm32"))]
pub use clock::SystemClock;
pub use clock::{ClientClock, ClockError, FixedClock};
pub use config::{
    ClientConfig, DEFAULT_CONFIRM_WINDOW, DEFAULT_MAX_EARLY_BYTES, DEFAULT_MAX_EARLY_EVENTS,
    DEFAULT_MAX_RAW_INPUT_BYTES,
};
pub use delivery::{ConfirmToken, DeliveryItem, DeliveryRecovery, EventDelivery};
pub use errors::{AssemblyError, ClientCoreError, ProtocolRejection, RawInputError, TrackerError};
pub use pending::{
    ExecutionPhase, ExecutionTracker, PendingInteraction, TrackedExecution, TrackerLimits,
};
pub use raep_client::{CancelSafeRead, Carrier, Handshake, Unanswered};
pub use requests::{RawInvocation, SubmissionRequest, TypedInvocation};
pub use session::NorthClient;
