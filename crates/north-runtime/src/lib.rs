//! Portable execution state, owned by the embedding host, independent of observers.
//!
//! A caller authenticates and authorizes before every scoped operation. An
//! execution has one attempt: persist its intent before dispatch, then settle
//! even if the caller disconnects. A fresh observation is not an instruction
//! to repeat work. The supervisor drives injected persistence and Norte SDK
//! models; the domain itself does not perform transport or backend I/O.
//!
//! Identifiers from different domains are not interchangeable:
//!
//! ```compile_fail
//! use north_runtime::{PrincipalId, ScopeId, Owner};
//! fn misplaced(scope: ScopeId, principal: PrincipalId) -> Owner {
//!     Owner::new(scope, principal)
//! }
//! ```

mod identity;
mod lifecycle;
mod result;
mod session_policy;
mod store;
mod submission;
pub mod supervisor;

pub use identity::{
    AdmissionGeneration, ExecutionId, Fingerprint, InvalidInput, Owner, PrincipalId, RequestKey,
    ScopeId, SessionId,
};
pub use lifecycle::{
    Change, Cursor, InvalidTransition, Observation, Outcome, Revision, Snapshot, State,
};
pub use norte_core::Usage;
pub use result::{
    EncodedResult, ResultContract, ResultLifetime, ResultReadScope, RetainedStatus, RetentionPolicy,
};
pub use session_policy::{SessionAgentBinding, SessionKind};
pub use store::{
    Admission, GenerationWatermarks, SessionWatermark, Store, StoreError, Stored, recover,
};
pub use submission::Submission;
