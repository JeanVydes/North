//! Standard RAEP operations for conversation management.
//!
//! All operations are owned by this domain crate and are independent of the
//! backend that implements [`ConversationStore`]. A backend such as the
//! JSONL extension only registers the domain's standard operation source:
//!
//! - `north.conversations.create` (mutating)
//! - `north.conversations.list` (read-only)
//! - `north.conversations.get` (read-only)
//! - `north.conversations.read` (read-only, snapshot-consistent, native messages)
//! - `north.conversations.resolve` (read-only)
//! - `north.conversations.rename` (mutating)
//! - `north.conversations.fork` (mutating)
//! - `north.conversations.revert` (mutating)
//! - `north.conversations.delete` (mutating)

mod convert;
mod create;
mod delete;
mod fork;
mod get;
mod list;
mod read;
mod rename;
mod resolve;
mod revert;

use crate::{ConversationStore, ConversationWriter, PageLimit, StoreError, Wait};
use north_conversations_contract::{
    CREATE_NAME, CREATE_VERSION, DEFAULT_LIMIT, DELETE_NAME, DELETE_VERSION, FORK_NAME,
    FORK_VERSION, GET_NAME, GET_VERSION, LIST_NAME, LIST_VERSION, MAX_LIMIT, READ_NAME,
    READ_VERSION, RENAME_NAME, RENAME_VERSION, RESOLVE_NAME, RESOLVE_VERSION, REVERT_NAME,
    REVERT_VERSION,
};
use north_operation_api::{
    ContractVersion, ExtensionName, InvocationContext, InvocationView, OperationContractId,
    OperationError, OperationRegistrar, OperationSource, ResourceRef, RuntimeError, ScopeCheck,
};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

/// Shared store handle consumed by the conversation operations.
pub(crate) type Store = dyn ConversationStore<Writer = ConversationWriter>;

const WAIT_SECONDS: u64 = 10;

fn op_id(name: &str, version: &str) -> Result<OperationContractId, OperationError> {
    Ok(OperationContractId {
        name: ExtensionName::new(name).map_err(|_| OperationError::Unavailable)?,
        version: ContractVersion::new(version).map_err(|_| OperationError::Unavailable)?,
    })
}

/// Bounded wait used by blocking operations. When the supervisor provides a
/// cancellation token, waiting for locks observes it; already-started
/// physical work is never abandoned (the supervisor settles it).
pub(crate) fn wait(cancellation: Option<&CancellationToken>) -> Wait {
    match cancellation {
        Some(token) => Wait::with_cancellation(Duration::from_secs(WAIT_SECONDS), token.clone()),
        None => Wait::new(Duration::from_secs(WAIT_SECONDS)),
    }
}

/// Error returned when a blocking storage task cannot be joined.
pub(crate) fn blocking_failure() -> RuntimeError {
    RuntimeError::Failed {
        message: "conversation storage task failed".to_owned(),
        retryable: false,
    }
}

/// Error returned when a cancelled operation is observed before starting.
pub(crate) fn cancelled_failure() -> RuntimeError {
    RuntimeError::Failed {
        message: "conversation operation was cancelled".to_owned(),
        retryable: false,
    }
}

/// Validates that a supervised invocation targets a session.
pub(crate) fn check_invocation(invocation: &InvocationView) -> Result<(), RuntimeError> {
    if matches!(invocation.resource(), ResourceRef::Session(_)) {
        Ok(())
    } else {
        Err(RuntimeError::NotFound)
    }
}

/// Validates that a read-only invocation targets a session.
pub(crate) fn check_context(context: &InvocationContext) -> Result<(), RuntimeError> {
    if matches!(context.key().resource(), ResourceRef::Session(_)) {
        Ok(())
    } else {
        Err(RuntimeError::NotFound)
    }
}

/// Maps storage failures to transport-neutral runtime errors.
pub(crate) fn store_error(error: &StoreError) -> RuntimeError {
    match error {
        StoreError::InvalidInput(_) => RuntimeError::InvalidIdentifier,
        StoreError::NotFound { .. }
        | StoreError::SnapshotUnavailable
        | StoreError::InvalidWriter => RuntimeError::NotFound,
        StoreError::AlreadyExists { .. } => RuntimeError::Conflict {
            reason: "conversation already exists".to_owned(),
        },
        StoreError::RetiredConversation { .. } => RuntimeError::Conflict {
            reason: "conversation was retired".to_owned(),
        },
        StoreError::RevisionConflict { .. } => RuntimeError::Conflict {
            reason: "content revision conflict".to_owned(),
        },
        StoreError::OperationConflict { .. } => RuntimeError::Conflict {
            reason: "conversation operation conflict".to_owned(),
        },
        StoreError::LimitExceeded(_) => RuntimeError::Conflict {
            reason: "capacity".to_owned(),
        },
        StoreError::Cancelled => RuntimeError::Failed {
            message: "conversation operation was cancelled".to_owned(),
            retryable: false,
        },
        StoreError::TimedOut => RuntimeError::Failed {
            message: "conversation operation timed out".to_owned(),
            retryable: true,
        },
        StoreError::OutcomeUnknown { .. } => RuntimeError::OutcomeUnknown {
            message: "conversation operation outcome is unknown".to_owned(),
        },
        _ => RuntimeError::Failed {
            message: "conversation storage failed".to_owned(),
            retryable: false,
        },
    }
}

/// Validates a requested page size against the explicit contract range.
pub(crate) fn page_limit(requested: Option<usize>) -> Result<PageLimit, RuntimeError> {
    let size = requested.unwrap_or(DEFAULT_LIMIT);
    if !(PageLimit::MIN..=MAX_LIMIT).contains(&size) {
        return Err(RuntimeError::InvalidIdentifier);
    }
    PageLimit::new(size).map_err(|error| store_error(&error))
}

/// Whether `contract` is one of the standard contracts this source owns.
fn is_standard_contract(contract: &OperationContractId) -> bool {
    matches!(
        (contract.name.as_str(), contract.version.as_str()),
        (CREATE_NAME, CREATE_VERSION)
            | (LIST_NAME, LIST_VERSION)
            | (GET_NAME, GET_VERSION)
            | (READ_NAME, READ_VERSION)
            | (RESOLVE_NAME, RESOLVE_VERSION)
            | (RENAME_NAME, RENAME_VERSION)
            | (FORK_NAME, FORK_VERSION)
            | (REVERT_NAME, REVERT_VERSION)
            | (DELETE_NAME, DELETE_VERSION)
    )
}

/// Standard [`OperationSource`] exposing the complete conversation
/// contract for one backend-independent store.
///
/// # Authority
///
/// The stock North daemon has exactly one authenticated principal and one
/// owner scope (`Principal` + `Owner` in `north-daemon`), and stored
/// conversations are owner-global, deliberately not scoped to a RAEP
/// session (conversation and session are separate concepts). Under that
/// single-owner model, an attached controller session for that principal
/// plus the exact operation contract is the complete authority over the
/// owner's conversations; there is no per-conversation ACL to check. A
/// future multi-tenant or multi-user host must introduce domain resource
/// authorization for conversations before admission rather than inferring
/// conversation ownership from RAEP session identity.
pub struct ConversationOperationSource {
    store: Arc<Store>,
}

impl ConversationOperationSource {
    /// Builds the standard source registering every conversation operation.
    ///
    /// # Errors
    /// Returns [`OperationError`] if any canonical contract identifier is
    /// invalid.
    pub fn standard(store: Arc<Store>) -> Result<Arc<dyn OperationSource>, OperationError> {
        Ok(Arc::new(ConversationOperationSource { store }))
    }
}

impl OperationSource for ConversationOperationSource {
    fn register(&self, registrar: &mut OperationRegistrar<'_>) -> Result<(), OperationError> {
        // Each handler is paired with its own named contract right at the
        // registration site; there is no positional contract table.
        registrar.register_supervised(create::CreateOperation {
            store: Arc::clone(&self.store),
            id: op_id(CREATE_NAME, CREATE_VERSION)?,
        })?;
        registrar.register_read_only(list::ListOperation {
            store: Arc::clone(&self.store),
            id: op_id(LIST_NAME, LIST_VERSION)?,
        })?;
        registrar.register_read_only(get::GetOperation {
            store: Arc::clone(&self.store),
            id: op_id(GET_NAME, GET_VERSION)?,
        })?;
        registrar.register_read_only(read::ReadOperation {
            store: Arc::clone(&self.store),
            id: op_id(READ_NAME, READ_VERSION)?,
        })?;
        registrar.register_read_only(resolve::ResolveOperation {
            store: Arc::clone(&self.store),
            id: op_id(RESOLVE_NAME, RESOLVE_VERSION)?,
        })?;
        registrar.register_supervised(rename::RenameOperation {
            store: Arc::clone(&self.store),
            id: op_id(RENAME_NAME, RENAME_VERSION)?,
        })?;
        registrar.register_supervised(fork::ForkOperation {
            store: Arc::clone(&self.store),
            id: op_id(FORK_NAME, FORK_VERSION)?,
        })?;
        registrar.register_supervised(revert::RevertOperation {
            store: Arc::clone(&self.store),
            id: op_id(REVERT_NAME, REVERT_VERSION)?,
        })?;
        registrar.register_supervised(delete::DeleteOperation {
            store: Arc::clone(&self.store),
            id: op_id(DELETE_NAME, DELETE_VERSION)?,
        })
    }

    fn authorize(&self, check: &ScopeCheck) -> bool {
        let Some(contract) = &check.operation else {
            return false;
        };
        if !is_standard_contract(contract) {
            return false;
        }
        match (&check.scope, &check.resource) {
            (
                north_operation_api::Scope::Standard(north_operation_api::StandardScope::Discover),
                ResourceRef::Server,
            ) => true,
            (north_operation_api::Scope::Extension(name), ResourceRef::Session(_)) => {
                name == &contract.name
            }
            _ => false,
        }
    }
}

/// Common descriptor fields of one standard conversation operation.
pub(crate) struct Declaration {
    pub(crate) id: OperationContractId,
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) input_schema: schemars::Schema,
    pub(crate) output_schema: schemars::Schema,
    pub(crate) side_effect: north_operation_api::SideEffect,
    pub(crate) idempotency: north_operation_api::Idempotency,
}

pub(crate) fn declaration(declaration: Declaration) -> north_operation_api::OperationDescriptor {
    north_operation_api::OperationDescriptor {
        id: declaration.id.clone(),
        title: declaration.title,
        description: Some(declaration.description),
        input_schema: declaration.input_schema.into(),
        output_schema: declaration.output_schema.into(),
        scope: north_operation_api::Scope::Extension(declaration.id.name),
        resources: vec![north_operation_api::ResourceKind::Session],
        requires: north_operation_api::CapabilitySet::new(),
        side_effect: declaration.side_effect,
        mode: north_operation_api::InvocationMode::Immediate,
        idempotency: declaration.idempotency,
    }
}
