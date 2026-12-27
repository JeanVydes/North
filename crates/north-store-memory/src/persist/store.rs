//! [`Store`] implementation for [`super::PersistentMemory`].

use std::{future::Future, num::NonZeroUsize};

use north_runtime::{
    Admission, AdmissionGeneration, Change, Cursor, ExecutionId, Fingerprint, GenerationWatermarks,
    Observation, Owner, RequestKey, ResultReadScope, RetainedStatus, Revision, SessionId,
    SessionKind, Snapshot, Store, StoreError, Submission,
};

use super::mutate::Out;
use super::{PersistenceError, PersistentMemory, map_infallible};

fn on_poll<T, F>(operation: F) -> impl Future<Output = Out<T>> + Send
where
    F: FnOnce() -> Out<T> + Send,
{
    let mut operation = Some(operation);
    std::future::poll_fn(move |_| {
        std::task::Poll::Ready(
            operation
                .take()
                .ok_or(StoreError::Corrupt)
                .and_then(|run| run()),
        )
    })
}

impl Store for PersistentMemory {
    type Error = PersistenceError;

    fn supports_generations(&self) -> bool {
        true
    }

    fn generation_watermarks(
        &self,
        owner: &Owner,
    ) -> impl Future<Output = Out<Option<GenerationWatermarks>>> + Send {
        on_poll(move || Ok(Some(self.lock()?.tables.generation_watermarks(owner))))
    }

    fn check_result_support(&self) -> Out<()> {
        self.lock()?
            .tables
            .result_limits
            .as_ref()
            .map(|_| ())
            .ok_or(StoreError::Unsupported)
    }

    fn read_retained(
        &self,
        scope: &ResultReadScope,
    ) -> impl Future<Output = Out<RetainedStatus>> + Send {
        on_poll(move || map_infallible(self.lock()?.tables.read_result(scope)))
    }

    fn create(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
    ) -> impl Future<Output = Out<SessionId>> + Send {
        self.create_in_generation(
            owner,
            key,
            fingerprint,
            session,
            AdmissionGeneration::INITIAL,
        )
    }

    fn create_in_generation(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
        generation: AdmissionGeneration,
    ) -> impl Future<Output = Out<SessionId>> + Send {
        on_poll(move || self.create_session_op(owner, key, fingerprint, session, None, generation))
    }

    fn create_with_agent(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
        agent: &str,
    ) -> impl Future<Output = Out<SessionId>> + Send {
        self.create_with_agent_in_generation(
            owner,
            key,
            fingerprint,
            session,
            agent,
            AdmissionGeneration::INITIAL,
        )
    }

    fn create_with_agent_in_generation(
        &self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
        agent: &str,
        generation: AdmissionGeneration,
    ) -> impl Future<Output = Out<SessionId>> + Send {
        let agent = agent.to_owned();
        on_poll(move || {
            self.create_session_op(owner, key, fingerprint, session, Some(agent), generation)
        })
    }

    fn exists(&self, owner: &Owner, session: &SessionId) -> impl Future<Output = Out<bool>> + Send {
        on_poll(move || Ok(self.lock()?.tables.contains(owner, session)))
    }

    fn session_kind(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl Future<Output = Out<Option<SessionKind>>> + Send {
        on_poll(move || Ok(self.lock()?.tables.session_kind_of(owner, session)))
    }

    fn session_agent(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl Future<Output = Out<Option<String>>> + Send {
        on_poll(move || Ok(self.lock()?.tables.session_agent_of(owner, session)))
    }

    fn record_session_agent(
        &self,
        owner: &Owner,
        session: &SessionId,
        agent: &str,
    ) -> impl Future<Output = Out<()>> + Send {
        let agent = agent.to_owned();
        on_poll(move || self.record_session_agent_op(owner, session, agent))
    }

    fn close(&self, owner: &Owner, session: &SessionId) -> impl Future<Output = Out<()>> + Send {
        on_poll(move || self.close_op(owner, session))
    }

    fn retire_session_generation(
        &self,
        owner: &Owner,
        session: &SessionId,
        new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Out<usize>> + Send {
        on_poll(move || {
            self.mutate_snapshot(|t| {
                map_infallible(t.retire_session_generation(owner, session, new_floor))
            })
        })
    }

    fn retire_sessionless_generation(
        &self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Out<usize>> + Send {
        on_poll(move || {
            self.mutate_snapshot(|t| {
                map_infallible(t.retire_sessionless_generation(owner, new_floor))
            })
        })
    }

    fn retire_closed_sessions(
        &self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Out<usize>> + Send {
        on_poll(move || {
            self.mutate_snapshot(|t| map_infallible(t.retire_closed_sessions(owner, new_floor)))
        })
    }

    fn retire_scope(
        &self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Out<usize>> + Send {
        on_poll(move || self.mutate_snapshot(|t| map_infallible(t.retire_scope(owner, new_floor))))
    }

    fn belongs_to_session(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        session: &SessionId,
    ) -> impl Future<Output = Out<bool>> + Send {
        on_poll(move || {
            Ok(self
                .lock()?
                .tables
                .belongs_to_session_of(owner, id, session))
        })
    }

    fn receipt(
        &self,
        owner: &Owner,
        request: &Submission,
    ) -> impl Future<Output = Out<Option<ExecutionId>>> + Send {
        on_poll(move || map_infallible(self.lock()?.tables.receipt(owner, request)))
    }

    fn admit(
        &self,
        owner: &Owner,
        request: &Submission,
    ) -> impl Future<Output = Out<Admission>> + Send {
        on_poll(move || self.admit_op(owner, request))
    }

    fn snapshot(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> impl Future<Output = Out<Snapshot>> + Send {
        on_poll(move || {
            self.lock()?
                .tables
                .executions
                .iter()
                .find(|e| &e.owner == owner && &e.id == id)
                .map(|e| e.value.clone())
                .ok_or(StoreError::Missing)
        })
    }

    fn change(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        expected: Revision,
        change: Change<'_>,
    ) -> impl Future<Output = Out<Snapshot>> + Send {
        on_poll(move || self.change_op(owner, id, expected, change))
    }

    fn request_cancel(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> impl Future<Output = Out<Snapshot>> + Send {
        on_poll(move || self.cancel_op(owner, id))
    }

    fn next(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        after: Cursor,
    ) -> impl Future<Output = Out<Option<(Cursor, Observation)>>> + Send {
        on_poll(move || map_infallible(self.lock()?.tables.next_observation(owner, id, after)))
    }

    fn pending(
        &self,
        owner: &Owner,
        bound: NonZeroUsize,
    ) -> impl Future<Output = Out<Vec<(ExecutionId, Snapshot)>>> + Send {
        on_poll(move || map_infallible(self.lock()?.tables.pending_records(owner, bound)))
    }
}
