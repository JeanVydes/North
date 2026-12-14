//! Portable execution state, owned by the embedding host, independent of observers.
//!
//! A caller authenticates and authorizes before every scoped operation. An
//! execution has one attempt: persist its intent before dispatch, then settle
//! even if the caller disconnects. A fresh observation is not an instruction
//! to repeat work. This library does not perform transport or backend I/O.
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
mod store;

pub use identity::{
    Delta, ExecutionId, Fingerprint, InvalidInput, Owner, PrincipalId, Prompt, RequestKey, ScopeId,
    SessionId,
};
pub use lifecycle::{
    Change, Cursor, InvalidTransition, Observation, Outcome, Revision, Snapshot, State, Usage,
};
pub use store::{Admission, Store, StoreError, Stored, Submission, recover};
