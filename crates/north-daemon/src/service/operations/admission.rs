//! Admission of an authenticated operation into the host supervisor.
use north_operation_api::OperationContractId;
use north_operation_api::{Admission, InvocationView, RetainedCodec, RetentionSpec, RuntimeError};
use north_runtime::supervisor::{SupervisionError, Supervisor, admit_settling_behavior};
use north_runtime::{
    Admission as RuntimeAdmission, ExecutionId, Fingerprint, Owner, RequestKey, SessionId, Store,
    Submission,
};
use raep_ports::BoxFuture;
use sha2::{Digest, Sha256};
use std::any::Any;
use tokio_util::sync::CancellationToken;
#[path = "admission/retention.rs"]
mod retention;

/// Runtime admission bound to one daemon supervisor and owner.
pub(super) struct Admit<S: Store> {
    pub(super) supervisor: Supervisor<S>,
    pub(super) owner: Owner,
    pub(super) revoked: CancellationToken,
    pub(super) retention: crate::retention::RetentionLimits,
}

impl<S: Store + Send + Sync + 'static> Admission for Admit<S> {
    fn admit_retained(
        &self,
        invocation: InvocationView,
        contract: OperationContractId,
        policy: RetentionSpec,
        codec: RetainedCodec,
        cancellation: CancellationToken,
        work: BoxFuture<'static, Box<dyn Any + Send>>,
    ) -> BoxFuture<'static, Result<Vec<u8>, RuntimeError>> {
        let supervisor = self.supervisor.clone();
        let owner = self.owner.clone();
        let revoked = self.revoked.clone();
        let limits = self.retention;
        Box::pin(retention::admit(
            supervisor,
            owner,
            revoked,
            limits,
            retention::Request {
                invocation,
                contract,
                policy,
                codec,
                cancellation,
                work,
            },
        ))
    }

    fn read_retained(
        &self,
        invocation: InvocationView,
        contract: OperationContractId,
        policy: RetentionSpec,
    ) -> BoxFuture<'static, Result<Vec<u8>, RuntimeError>> {
        let supervisor = self.supervisor.clone();
        let owner = self.owner.clone();
        let revoked = self.revoked.clone();
        let limits = self.retention;
        Box::pin(async move {
            let (submission, policy) = retention::prepare(
                &supervisor,
                &owner,
                &revoked,
                limits,
                &invocation,
                contract,
                policy,
            )
            .await?;
            retention::read(&supervisor, &owner, revoked, &submission, &policy).await
        })
    }

    fn admit(
        &self,
        invocation: InvocationView,
        cancellation: CancellationToken,
        work: BoxFuture<'static, Box<dyn Any + Send>>,
    ) -> BoxFuture<'static, Result<Box<dyn Any + Send>, RuntimeError>> {
        let supervisor = self.supervisor.clone();
        let owner = self.owner.clone();
        Box::pin(async move {
            if invocation.principal().tenant.is_some()
                || invocation.principal().subject.as_str() != owner.principal().as_str()
            {
                return Err(RuntimeError::Denied {
                    reason: "operation principal is not the host owner".to_owned(),
                });
            }
            let session = match invocation.resource() {
                north_operation_api::ResourceRef::Session(id) => {
                    Some(SessionId::new(id.as_str()).map_err(|_| RuntimeError::InvalidIdentifier)?)
                }
                north_operation_api::ResourceRef::Server => None,
                _ => return Err(RuntimeError::InvalidIdentifier),
            };
            if let Some(session) = &session
                && !supervisor
                    .exists(&owner, session)
                    .await
                    .map_err(|error| admission_error(&error))?
            {
                return Err(RuntimeError::NotFound);
            }
            let submission = submission(&invocation, &owner, session)?;
            let (admission, receiver) = admit_settling_behavior(
                &supervisor,
                &owner,
                submission,
                move |_id, stopped, _scope| {
                    let cancellation = cancellation.clone();
                    Ok::<_, std::convert::Infallible>(async move {
                        let mut work = std::pin::pin!(work);
                        tokio::select! {
                            biased;
                            () = stopped => {
                                cancellation.cancel();
                                drop(work.await);
                                None
                            }
                            value = &mut work => Some(value),
                        }
                    })
                },
            )
            .await
            .map_err(|error| admission_error(&error))?;
            match admission {
                RuntimeAdmission::Fresh(_) => {}
                RuntimeAdmission::Replay(_) => {
                    return Err(RuntimeError::OutcomeUnknown {
                        message: "the invocation was already admitted and its transient result is not recoverable".to_owned(),
                    });
                }
            }
            let Some(receiver) = receiver else {
                return Err(RuntimeError::OutcomeUnknown {
                    message: "no result channel was reserved".to_owned(),
                });
            };
            match receiver.await {
                Ok(Some(value)) => Ok(value),
                Ok(None) => Err(RuntimeError::Conflict {
                    reason: "cancelled".to_owned(),
                }),
                Err(_) => Err(RuntimeError::OutcomeUnknown {
                    message: "the admitted behavior did not deliver a result".to_owned(),
                }),
            }
        })
    }
}

/// Preserve admission categories within RAEP's transport-neutral errors.
fn admission_error<E>(error: &SupervisionError<E>) -> RuntimeError {
    let reason = match error {
        SupervisionError::Limit | SupervisionError::CancellationLimit => "capacity-exhausted",
        SupervisionError::Closed | SupervisionError::CancellationClosed => "shutdown",
        SupervisionError::Cancelled => "cancelled",
        SupervisionError::Conflict => "conflict",
        SupervisionError::Retired => "generation-retired",
        SupervisionError::Binding => "binding-mismatch",
        SupervisionError::Limits => "limits-exceeded",
        SupervisionError::Unsupported => return RuntimeError::Unsupported,
        SupervisionError::Missing => return RuntimeError::NotFound,
        SupervisionError::Unknown
        | SupervisionError::ObservationLimit
        | SupervisionError::Task(_) => {
            return RuntimeError::OutcomeUnknown {
                message: "the operation outcome is unknown".to_owned(),
            };
        }
        SupervisionError::Corrupt
        | SupervisionError::Store(_)
        | SupervisionError::Inference(_)
        | SupervisionError::IncompleteInference => {
            return RuntimeError::Failed {
                message: "operation supervision failed".to_owned(),
                retryable: false,
            };
        }
    };
    RuntimeError::Conflict {
        reason: reason.to_owned(),
    }
}

/// Stable runtime identity for one RAEP invocation.
///
/// The key is scoped by the owner and derived from the caller's invocation
/// identity; the fingerprint commits the request semantics RAEP validated.
fn submission(
    invocation: &InvocationView,
    owner: &Owner,
    session: Option<SessionId>,
) -> Result<Submission, RuntimeError> {
    let key = digest(&[
        b"north/host/operation/key/v1",
        invocation.invocation().as_str().as_bytes(),
    ]);
    let fingerprint = digest(&[
        b"north/host/operation/fingerprint/v1",
        invocation.invocation().as_str().as_bytes(),
        invocation.fingerprint(),
    ]);
    // RAEP invocation identities are scoped to the target resource. Include
    // the same scope in North execution identities, including after reclamation.
    let session_id = session.as_ref().map_or("", SessionId::as_str);
    let execution = digest(&[
        b"north/host/operation/execution/v2",
        owner.principal().as_str().as_bytes(),
        owner.scope().as_str().as_bytes(),
        if session.is_some() {
            b"session"
        } else {
            b"server"
        },
        session_id.as_bytes(),
        invocation.invocation().as_str().as_bytes(),
    ]);
    let key = RequestKey::new(key).map_err(|_| RuntimeError::InvalidIdentifier)?;
    let fingerprint = Fingerprint::new(fingerprint).map_err(|_| RuntimeError::InvalidIdentifier)?;
    let execution = ExecutionId::new(execution).map_err(|_| RuntimeError::InvalidIdentifier)?;
    Ok(Submission::new(session, key, fingerprint, execution))
}

fn digest(fields: &[&[u8]]) -> String {
    let mut hash = Sha256::new();
    for field in fields {
        hash.update(u64::try_from(field.len()).unwrap_or(u64::MAX).to_be_bytes());
        hash.update(field);
    }
    format!("{:x}", hash.finalize())
}
