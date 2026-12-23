//! Bounded, versioned result codecs for explicitly retained operations.
use super::{Admitted, Behavior, InvocationView};
use raep_ports::{InvocationContext, RuntimeError};
use raep_types::OperationContractId;
use serde::{Serialize, de::DeserializeOwned};
use std::future::Future;
use std::{
    io::Cursor,
    num::{NonZeroU64, NonZeroUsize},
};
use tokio_util::sync::CancellationToken;

/// Requested retention budget. The host validates it against its own limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetentionSpec {
    /// Maximum encoded result bytes reserved before effects.
    pub max_bytes: NonZeroUsize,
    /// Lifetime after settlement, in milliseconds.
    pub ttl_millis: NonZeroU64,
}

/// Consuming codec for the canonical JSON representation, version 1.
#[derive(Clone, Copy)]
pub struct RetainedCodec {
    /// Encode into the pre-reserved buffer without allocating an intermediate body.
    pub encode: fn(Admitted, &mut [u8]) -> Option<usize>,
}

fn encode<R: Serialize + Send + 'static>(value: Admitted, bytes: &mut [u8]) -> Option<usize> {
    let value = value.downcast::<R>().ok()?;
    let mut cursor = Cursor::new(bytes);
    serde_json::to_writer(&mut cursor, &*value).ok()?;
    usize::try_from(cursor.position()).ok()
}

fn decode<R: DeserializeOwned>(bytes: &[u8]) -> Result<R, RuntimeError> {
    serde_json::from_slice(bytes).map_err(|_| RuntimeError::OutcomeUnknown {
        message: "retained result does not match its codec".to_owned(),
    })
}

impl Behavior {
    /// Run once with pre-reserved retention, then decode the settled result.
    ///
    /// # Errors
    /// Returns admission, retention or decoding failures.
    pub async fn admit_retained<F, R>(
        &self,
        context: &InvocationContext,
        contract: OperationContractId,
        policy: RetentionSpec,
        cancellation: CancellationToken,
        work: F,
    ) -> Result<R, RuntimeError>
    where
        F: Future<Output = R> + Send + 'static,
        R: Serialize + DeserializeOwned + Send + 'static,
    {
        let invocation = InvocationView::from_context(context);
        let work = Box::pin(async move { Box::new(work.await) as Admitted });
        let bytes = self
            .admission
            .admit_retained(
                invocation,
                contract,
                policy,
                RetainedCodec {
                    encode: encode::<R>,
                },
                cancellation,
                work,
            )
            .await?;
        decode(&bytes)
    }

    /// Read the original result without admitting or repeating work.
    ///
    /// # Errors
    /// Returns a missing, expired, unauthorized or invalid result.
    pub async fn read_retained<R: DeserializeOwned>(
        &self,
        context: &InvocationContext,
        contract: OperationContractId,
        policy: RetentionSpec,
    ) -> Result<R, RuntimeError> {
        let bytes = self
            .admission
            .read_retained(InvocationView::from_context(context), contract, policy)
            .await?;
        decode(&bytes)
    }
}
