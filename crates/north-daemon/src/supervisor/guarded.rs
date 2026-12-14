//! Private same-file bridge experiment. A ticket conveys the exact input
//! to the writer, not permission to run. No runtime dispatch on ambiguity.

use super::{Provider, Shared, SqliteStore, Supervised, SupervisionError, Supervisor};
use crate::store::bridge::{self, GuardedAdmission};
use north_runtime::{Admission, ExecutionId, Owner, Prompt, Submission};
use raep_ports::InvocationContext;
use std::{num::NonZeroUsize, sync::Arc};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub(super) enum Mode {
    Volatile,
    Guarded,
}

pub(super) struct Ticket {
    context: InvocationContext,
    binding: [u8; 32],
}

impl Supervisor {
    pub(crate) async fn start_guarded(
        store: Arc<SqliteStore>,
        provider: Provider,
        owner: &Owner,
        capacity: NonZeroUsize,
        recovery_bound: NonZeroUsize,
        stop: CancellationToken,
    ) -> Supervised<(Self, JoinHandle<Supervised<()>>)> {
        Self::launch(
            (store, Mode::Guarded),
            provider,
            owner,
            capacity,
            recovery_bound,
            stop,
        )
        .await
    }

    pub(crate) fn is_guarded(&self) -> bool {
        matches!(self.shared.mode, Mode::Guarded)
    }

    pub(crate) async fn submit_guarded(
        &self,
        owner: &Owner,
        request: Submission,
        prompt: Prompt,
        context: &InvocationContext,
        binding: [u8; 32],
    ) -> Supervised<ExecutionId> {
        let ticket = Ticket {
            context: context.clone(),
            binding,
        };
        self.enqueue(owner, request, prompt, Some(ticket)).await
    }
}

impl Ticket {
    pub(super) async fn admit(
        self,
        shared: &Arc<Shared>,
        owner: Owner,
        request: Submission,
    ) -> Supervised<Admission> {
        let result = shared
            .access(move |store| {
                bridge::admit(store, &owner, &request, &self.context, &self.binding)
            })
            .await?;
        match result {
            GuardedAdmission::Continue(admission) => Ok(admission),
            GuardedAdmission::SealedNoStart => Err(SupervisionError::SealedNoStart),
        }
    }

    pub(super) async fn reconcile(
        self,
        shared: &Arc<Shared>,
        owner: Owner,
        request: Submission,
    ) -> Supervised<ExecutionId> {
        let result = shared
            .access(move |store| {
                bridge::reconcile(store, &owner, &request, &self.context, &self.binding)
            })
            .await?;
        match result {
            GuardedAdmission::Continue(Admission::Replay(id)) => Ok(id),
            GuardedAdmission::Continue(Admission::Fresh(_)) => Err(SupervisionError::Corrupt),
            GuardedAdmission::SealedNoStart => Err(SupervisionError::SealedNoStart),
        }
    }
}
