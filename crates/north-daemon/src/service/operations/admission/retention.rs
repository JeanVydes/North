//! Retained admission and read-only replay over the existing supervisor and Store.
use super::super::retention_limits::{MAX_RESULT_BYTES, MAX_TTL_MILLIS};
use super::{admission_error, digest, submission};
use north_operation_api::{
    InvocationView, OperationContractId, RetainedCodec, RetentionSpec, RuntimeError,
};
use north_runtime::{
    Admission, Cursor, Observation, Outcome, Owner, ResultContract, ResultLifetime, RetainedStatus,
    RetentionPolicy, Store, Submission,
    supervisor::{Supervisor, admit_settling_behavior},
};
use raep_ports::BoxFuture;
use std::{any::Any, num::NonZeroU32};
use tokio_util::sync::CancellationToken;

pub(super) struct Request {
    pub invocation: InvocationView,
    pub contract: OperationContractId,
    pub policy: RetentionSpec,
    pub codec: RetainedCodec,
    pub cancellation: CancellationToken,
    pub work: BoxFuture<'static, Box<dyn Any + Send>>,
}

pub(super) async fn prepare<S: Store + Send + Sync + 'static>(
    supervisor: &Supervisor<S>,
    owner: &Owner,
    revoked: &CancellationToken,
    invocation: &InvocationView,
    contract: OperationContractId,
    policy: RetentionSpec,
) -> Result<(Submission, RetentionPolicy), RuntimeError> {
    if revoked.is_cancelled()
        || invocation.principal().tenant.is_some()
        || invocation.principal().subject.as_str() != owner.principal().as_str()
    {
        return Err(RuntimeError::NotFound);
    }
    if policy.max_bytes.get() > MAX_RESULT_BYTES || policy.ttl_millis.get() > MAX_TTL_MILLIS {
        return Err(RuntimeError::Conflict {
            reason: "retention-policy-limit".into(),
        });
    }
    let session = match invocation.resource() {
        north_operation_api::ResourceRef::Session(id) => Some(
            north_runtime::SessionId::new(id.as_str())
                .map_err(|_| RuntimeError::InvalidIdentifier)?,
        ),
        north_operation_api::ResourceRef::Server => None,
        _ => return Err(RuntimeError::InvalidIdentifier),
    };
    if let Some(session) = &session
        && !supervisor
            .exists(owner, session)
            .await
            .map_err(|error| admission_error(&error))?
    {
        return Err(RuntimeError::NotFound);
    }
    // Bind the encoding contract to its complete retention policy on reads too.
    let binding = digest(&[
        contract.name.as_str().as_bytes(),
        contract.version.as_str().as_bytes(),
        &policy.max_bytes.get().to_be_bytes(),
        &policy.ttl_millis.get().to_be_bytes(),
        if session.is_some() {
            b"session-close"
        } else {
            b"elapsed"
        },
    ]);
    let codec = ResultContract::new(
        format!("north.operation.json.v1/{binding}"),
        NonZeroU32::MIN,
    )
    .map_err(|_| RuntimeError::InvalidIdentifier)?;
    let lifetime = if session.is_some() {
        ResultLifetime::ElapsedOrSessionClose(policy.ttl_millis)
    } else {
        ResultLifetime::Elapsed(policy.ttl_millis)
    };
    let policy = RetentionPolicy::new(codec, lifetime, policy.max_bytes);
    Ok((submission(invocation, owner, session)?, policy))
}

pub(super) async fn admit<S: Store + Send + Sync + 'static>(
    supervisor: Supervisor<S>,
    owner: Owner,
    revoked: CancellationToken,
    request: Request,
) -> Result<Vec<u8>, RuntimeError> {
    let Request {
        invocation,
        contract,
        policy,
        codec,
        cancellation,
        work,
    } = request;
    let (submission, policy) =
        prepare(&supervisor, &owner, &revoked, &invocation, contract, policy).await?;
    let request = submission
        .clone()
        .retaining(
            policy.clone(),
            move |value: Option<Box<dyn Any + Send>>, bytes| {
                value
                    .and_then(|value| (codec.encode)(value, bytes))
                    .ok_or(())
            },
        )
        .map_err(|_| RuntimeError::InvalidIdentifier)?;
    let (admission, _) =
        admit_settling_behavior(&supervisor, &owner, request, move |_, stopped, _| {
            Ok::<_, std::convert::Infallible>(async move {
                tokio::pin!(work);
                tokio::select! {
                    biased;
                    () = stopped => { cancellation.cancel(); drop(work.await); None }
                    value = &mut work => Some(value),
                }
            })
        })
        .await
        .map_err(|error| admission_error(&error))?;
    let id = match admission {
        Admission::Fresh(id) | Admission::Replay(id) => id,
    };
    let mut cursor = Cursor::new(0);
    loop {
        let Some((next, event)) = supervisor
            .observations()
            .next(&owner, &id, cursor)
            .await
            .map_err(|error| admission_error(&error))?
        else {
            break;
        };
        cursor = next;
        if matches!(event, Observation::Terminal(_)) {
            break;
        }
    }
    read(&supervisor, &owner, revoked, &submission, &policy).await
}

pub(super) async fn read<S: Store + Send + Sync + 'static>(
    supervisor: &Supervisor<S>,
    owner: &Owner,
    revoked: CancellationToken,
    submission: &Submission,
    policy: &RetentionPolicy,
) -> Result<Vec<u8>, RuntimeError> {
    let reader = supervisor
        .retained_result_reader(
            owner,
            submission.session().cloned(),
            submission.execution().clone(),
            policy.contract().clone(),
            revoked,
        )
        .map_err(|error| admission_error(&error))?;
    match reader
        .read()
        .await
        .map_err(|error| admission_error(&error))?
    {
        RetainedStatus::Ready(bytes) => Ok(bytes),
        RetainedStatus::Pending => Err(RuntimeError::Conflict {
            reason: "result-pending".into(),
        }),
        RetainedStatus::Expired => Err(RuntimeError::Conflict {
            reason: "result-expired".into(),
        }),
        RetainedStatus::Unavailable(Outcome::Cancelled) => Err(RuntimeError::Conflict {
            reason: "cancelled".into(),
        }),
        RetainedStatus::Unavailable(Outcome::Failed) => Err(RuntimeError::Failed {
            message: "retained behavior failed".into(),
            retryable: false,
        }),
        RetainedStatus::Unavailable(Outcome::Completed | Outcome::Indeterminate) => {
            Err(RuntimeError::OutcomeUnknown {
                message: "retained outcome is unavailable".into(),
            })
        }
    }
}
