//! The public store port uses bounded in-process operations on first poll.
use std::{convert::Infallible, num::NonZeroUsize};

use north_runtime::{
    Admission, AdmissionGeneration, Change, Cursor, ExecutionId, Fingerprint, Observation, Owner,
    RequestKey, Revision, SessionId, SessionKind, Snapshot, State, Store, StoreError, Submission,
};

use super::{Memory, ResultOf, lock};

fn on_poll<T, F>(operation: F) -> impl std::future::Future<Output = ResultOf<T>> + Send
where
    F: FnOnce() -> ResultOf<T> + Send,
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

impl Store for Memory {
    type Error = Infallible;

    fn supports_generations(&self) -> bool {
        true
    }

    fn generation_watermarks(
        &self,
        owner: &Owner,
    ) -> impl std::future::Future<Output = ResultOf<Option<north_runtime::GenerationWatermarks>>> + Send
    {
        on_poll(move || Ok(Some(lock(&self.state)?.generation_watermarks(owner))))
    }

    fn acknowledge_observations(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> impl std::future::Future<Output = ResultOf<()>> + Send {
        on_poll(move || {
            let _ = lock(&self.state)?.acknowledge_observations_record(owner, id);
            Ok(())
        })
    }

    fn check_result_support(&self) -> ResultOf<()> {
        lock(&self.state)?
            .result_limits
            .as_ref()
            .map(|_| ())
            .ok_or(StoreError::Unsupported)
    }

    fn read_retained(
        &self,
        scope: &north_runtime::ResultReadScope,
    ) -> impl std::future::Future<Output = ResultOf<north_runtime::RetainedStatus>> + Send {
        on_poll(move || lock(&self.state)?.read_result(scope))
    }

    #[rustfmt::skip]
    fn create(&self, owner: &Owner, key: &RequestKey, fingerprint: &Fingerprint, session: &SessionId) -> impl std::future::Future<Output = ResultOf<SessionId>> + Send {
        self.create_in_generation(owner, key, fingerprint, session, AdmissionGeneration::INITIAL)
    }

    #[rustfmt::skip]
    fn create_in_generation(&self, owner: &Owner, key: &RequestKey, fingerprint: &Fingerprint, session: &SessionId, generation: AdmissionGeneration) -> impl std::future::Future<Output = ResultOf<SessionId>> + Send {
        on_poll(move || lock(&self.state)?.create_in_generation_record(owner, key, fingerprint, session, generation))
    }

    #[rustfmt::skip]
    fn create_with_agent(&self, owner: &Owner, key: &RequestKey, fingerprint: &Fingerprint, session: &SessionId, agent: &str) -> impl std::future::Future<Output = ResultOf<SessionId>> + Send {
        self.create_with_agent_in_generation(owner, key, fingerprint, session, agent, AdmissionGeneration::INITIAL)
    }

    #[rustfmt::skip]
    fn create_with_agent_in_generation(&self, owner: &Owner, key: &RequestKey, fingerprint: &Fingerprint, session: &SessionId, agent: &str, generation: AdmissionGeneration) -> impl std::future::Future<Output = ResultOf<SessionId>> + Send {
        let agent = agent.to_owned();
        on_poll(move || lock(&self.state)?.create_with_agent_record(owner, key, fingerprint, session, agent, generation))
    }
    fn exists(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<bool>> + Send {
        on_poll(move || Ok(lock(&self.state)?.contains(owner, session)))
    }

    fn session_kind(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<Option<SessionKind>>> + Send {
        on_poll(move || Ok(lock(&self.state)?.session_kind_of(owner, session)))
    }

    fn session_agent(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<Option<String>>> + Send {
        on_poll(move || Ok(lock(&self.state)?.session_agent_of(owner, session)))
    }

    fn record_session_agent(
        &self,
        owner: &Owner,
        session: &SessionId,
        agent: &str,
    ) -> impl std::future::Future<Output = ResultOf<()>> + Send {
        let agent = agent.to_owned();
        on_poll(move || lock(&self.state)?.record_session_agent_for(owner, session, agent))
    }
    fn close(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<()>> + Send {
        on_poll(move || lock(&self.state)?.close_session(owner, session))
    }
    #[rustfmt::skip]
    fn retire_session_generation(&self, owner: &Owner, session: &SessionId, new_floor: AdmissionGeneration) -> impl std::future::Future<Output = ResultOf<usize>> + Send {
        on_poll(move || lock(&self.state)?.retire_session_generation(owner, session, new_floor))
    }
    #[rustfmt::skip]
    fn retire_sessionless_generation(&self, owner: &Owner, new_floor: AdmissionGeneration) -> impl std::future::Future<Output = ResultOf<usize>> + Send {
        on_poll(move || lock(&self.state)?.retire_sessionless_generation(owner, new_floor))
    }
    #[rustfmt::skip]
    fn retire_closed_sessions(&self, owner: &Owner, new_floor: AdmissionGeneration) -> impl std::future::Future<Output = ResultOf<usize>> + Send {
        on_poll(move || lock(&self.state)?.retire_closed_sessions(owner, new_floor))
    }
    #[rustfmt::skip]
    fn retire_scope(&self, owner: &Owner, new_floor: AdmissionGeneration) -> impl std::future::Future<Output = ResultOf<usize>> + Send {
        on_poll(move || lock(&self.state)?.retire_scope(owner, new_floor))
    }
    fn belongs_to_session(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        session: &SessionId,
    ) -> impl std::future::Future<Output = ResultOf<bool>> + Send {
        on_poll(move || Ok(lock(&self.state)?.belongs_to_session_of(owner, id, session)))
    }
    fn receipt(
        &self,
        owner: &Owner,
        request: &Submission,
    ) -> impl std::future::Future<Output = ResultOf<Option<ExecutionId>>> + Send {
        on_poll(move || lock(&self.state)?.receipt(owner, request))
    }
    fn admit(
        &self,
        owner: &Owner,
        request: &Submission,
    ) -> impl std::future::Future<Output = ResultOf<Admission>> + Send {
        on_poll(move || lock(&self.state)?.admit_record(owner, request))
    }
    fn snapshot(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> impl std::future::Future<Output = ResultOf<Snapshot>> + Send {
        on_poll(move || self.read(owner, id, |e| Ok(e.value.clone())))
    }
    fn change(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        expected: Revision,
        change: Change<'_>,
    ) -> impl std::future::Future<Output = ResultOf<Snapshot>> + Send {
        on_poll(move || {
            if let Change::CompleteRetained(body) = change {
                return self.complete_result(owner, id, expected, body);
            }
            self.update(owner, id, |current| {
                if current.revision() != expected {
                    return Err(StoreError::Conflict);
                }
                Ok(Some(change))
            })
        })
    }
    fn request_cancel(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> impl std::future::Future<Output = ResultOf<Snapshot>> + Send {
        on_poll(move || {
            self.update(owner, id, |current| {
                Ok(matches!(current.state(), State::Admitted | State::Active)
                    .then_some(Change::Cancel))
            })
        })
    }
    fn next(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        after: Cursor,
    ) -> impl std::future::Future<Output = ResultOf<Option<(Cursor, Observation)>>> + Send {
        on_poll(move || lock(&self.state)?.next_observation(owner, id, after))
    }
    fn pending(
        &self,
        owner: &Owner,
        bound: NonZeroUsize,
    ) -> impl std::future::Future<Output = ResultOf<Vec<(ExecutionId, Snapshot)>>> + Send {
        on_poll(move || lock(&self.state)?.pending_records(owner, bound))
    }
}
