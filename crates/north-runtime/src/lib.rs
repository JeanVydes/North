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
mod store;
pub mod supervisor;

pub use identity::{
    ExecutionId, Fingerprint, InvalidInput, Owner, PrincipalId, RequestKey, ResultContract,
    ScopeId, SessionId,
};
pub use lifecycle::{
    Change, Cursor, InvalidTransition, Observation, Outcome, Revision, Snapshot, State,
};
pub use norte_core::Usage;
pub use result::{
    EncodedResult, MAX_OWNER_RESULT_SLOTS, MAX_RESULT_BYTES, MAX_RESULT_SLOTS, ResultTtl,
    RetainedResultStore, RetainedStatus, RetainedValue, RetentionPolicy, UtcMillis,
};
pub use store::{Admission, Store, StoreError, Stored, Submission, recover};
