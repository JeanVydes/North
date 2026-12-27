//! [`Store`] implementation for [`super::PersistentMemory`].

use std::{future::Future, num::NonZeroUsize};

use north_runtime::{
    Admission, AdmissionGeneration, Change, Cursor, ExecutionId, Fingerprint, GenerationWatermarks,
    Observation, Owner, RequestKey, ResultReadScope, RetainedStatus, Revision, SessionId,
    SessionKind, Snapshot, Store, StoreError, Submission,
};

use super::mutate::{
    Out, OwnedChange, ack_observations_op, admit_op, cancel_op, change_op, close_op,
    create_session_op, mutate_snapshot, record_session_agent_op,
};
use super::{PersistentMemory, map_infallible};

impl Store for PersistentMemory {
    type Error = super::PersistenceError;

    fn supports_generations(&self) -> bool {
        true
    }

    fn generation_watermarks(
        &self,
        owner: &Owner,
    ) -> impl Future<Output = Out<Option<GenerationWatermarks>>> + Send {
        let owner = owner.clone();
        self.read_state(move |tables| Ok(Some(tables.generation_watermarks(&owner))))
    }

    fn acknowledge_observations(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> impl Future<Output = Out<()>> + Send {
        let owner = owner.clone();
        let id = id.clone();
        self.dispatch(move |state| ack_observations_op(state, &owner, &id))
    }

    fn check_result_support(&self) -> Out<()> {
        if self.has_result_limits {
            Ok(())
        } else {
            Err(StoreError::Unsupported)
        }
    }

    fn read_retained(
        &self,
        scope: &ResultReadScope,
    ) -> impl Future<Output = Out<RetainedStatus>> + Send {
        let owned = scope.owned_copy();
        let check = scope.owned_copy();
        async move {
            let status = self
                .read_state(move |tables| map_infallible(tables.read_result(&owned)))
                .await?;
            if check.revoked() {
                return Err(StoreError::Missing);
            }
            Ok(status)
        }
    }

    #[rustfmt::skip]
    fn create(&self, owner: &Owner, key: &RequestKey, fingerprint: &Fingerprint, session: &SessionId) -> impl Future<Output = Out<SessionId>> + Send {
        self.create_in_generation(owner, key, fingerprint, session, AdmissionGeneration::INITIAL)
    }

    #[rustfmt::skip]
    fn create_in_generation(&self, owner: &Owner, key: &RequestKey, fingerprint: &Fingerprint, session: &SessionId, generation: AdmissionGeneration) -> impl Future<Output = Out<SessionId>> + Send {
        let (owner, key, fingerprint, session) = (owner.clone(), key.clone(), fingerprint.clone(), session.clone());
        self.dispatch(move |state| create_session_op(state, &owner, &key, &fingerprint, &session, None, generation))
    }

    #[rustfmt::skip]
    fn create_with_agent(&self, owner: &Owner, key: &RequestKey, fingerprint: &Fingerprint, session: &SessionId, agent: &str) -> impl Future<Output = Out<SessionId>> + Send {
        self.create_with_agent_in_generation(owner, key, fingerprint, session, agent, AdmissionGeneration::INITIAL)
    }

    #[rustfmt::skip]
    fn create_with_agent_in_generation(&self, owner: &Owner, key: &RequestKey, fingerprint: &Fingerprint, session: &SessionId, agent: &str, generation: AdmissionGeneration) -> impl Future<Output = Out<SessionId>> + Send {
        let (owner, key, fingerprint, session, agent) = (owner.clone(), key.clone(), fingerprint.clone(), session.clone(), agent.to_owned());
        self.dispatch(move |state| create_session_op(state, &owner, &key, &fingerprint, &session, Some(agent), generation))
    }

    fn exists(&self, owner: &Owner, session: &SessionId) -> impl Future<Output = Out<bool>> + Send {
        let (owner, session) = (owner.clone(), session.clone());
        self.read_state(move |tables| Ok(tables.contains(&owner, &session)))
    }

    fn session_kind(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl Future<Output = Out<Option<SessionKind>>> + Send {
        let (owner, session) = (owner.clone(), session.clone());
        self.read_state(move |tables| Ok(tables.session_kind_of(&owner, &session)))
    }

    fn session_agent(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> impl Future<Output = Out<Option<String>>> + Send {
        let (owner, session) = (owner.clone(), session.clone());
        self.read_state(move |tables| Ok(tables.session_agent_of(&owner, &session)))
    }

    fn record_session_agent(
        &self,
        owner: &Owner,
        session: &SessionId,
        agent: &str,
    ) -> impl Future<Output = Out<()>> + Send {
        let (owner, session, agent) = (owner.clone(), session.clone(), agent.to_owned());
        self.dispatch(move |state| record_session_agent_op(state, &owner, &session, agent))
    }

    fn close(&self, owner: &Owner, session: &SessionId) -> impl Future<Output = Out<()>> + Send {
        let (owner, session) = (owner.clone(), session.clone());
        self.dispatch(move |state| close_op(state, &owner, &session))
    }

    fn retire_session_generation(
        &self,
        owner: &Owner,
        session: &SessionId,
        new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Out<usize>> + Send {
        let (owner, session) = (owner.clone(), session.clone());
        self.dispatch(move |state| {
            mutate_snapshot(state, |t| {
                map_infallible(t.retire_session_generation(&owner, &session, new_floor))
            })
        })
    }

    fn retire_sessionless_generation(
        &self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Out<usize>> + Send {
        let owner = owner.clone();
        self.dispatch(move |state| {
            mutate_snapshot(state, |t| {
                map_infallible(t.retire_sessionless_generation(&owner, new_floor))
            })
        })
    }

    fn retire_closed_sessions(
        &self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Out<usize>> + Send {
        let owner = owner.clone();
        self.dispatch(move |state| {
            mutate_snapshot(state, |t| {
                map_infallible(t.retire_closed_sessions(&owner, new_floor))
            })
        })
    }

    fn retire_scope(
        &self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> impl Future<Output = Out<usize>> + Send {
        let owner = owner.clone();
        self.dispatch(move |state| {
            mutate_snapshot(state, |t| map_infallible(t.retire_scope(&owner, new_floor)))
        })
    }

    fn belongs_to_session(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        session: &SessionId,
    ) -> impl Future<Output = Out<bool>> + Send {
        let (owner, id, session) = (owner.clone(), id.clone(), session.clone());
        self.read_state(move |tables| Ok(tables.belongs_to_session_of(&owner, &id, &session)))
    }

    fn receipt(
        &self,
        owner: &Owner,
        request: &Submission,
    ) -> impl Future<Output = Out<Option<ExecutionId>>> + Send {
        let (owner, request) = (owner.clone(), request.clone());
        self.read_state(move |tables| map_infallible(tables.receipt(&owner, &request)))
    }

    fn admit(
        &self,
        owner: &Owner,
        request: &Submission,
    ) -> impl Future<Output = Out<Admission>> + Send {
        let (owner, request) = (owner.clone(), request.clone());
        self.dispatch(move |state| admit_op(state, &owner, &request))
    }

    fn snapshot(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> impl Future<Output = Out<Snapshot>> + Send {
        let (owner, id) = (owner.clone(), id.clone());
        self.read_state(move |tables| {
            tables
                .executions
                .iter()
                .find(|e| e.owner == owner && e.id == id)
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
        let (owner, id) = (owner.clone(), id.clone());
        async move {
            let (mutation, target_body) = match change {
                Change::CompleteRetained(body) => {
                    let src = body.as_ref().ok_or(StoreError::Conflict)?;
                    let copy = north_runtime::EncodedResult::from_persisted(
                        src.contract().clone(),
                        src.bytes(),
                        src.reservation(),
                    )
                    .ok_or(StoreError::Limit)?;
                    (OwnedChange::CompleteRetained(copy), Some(body))
                }
                other => (OwnedChange::from_borrowed(other)?, None),
            };
            let snapshot = self
                .dispatch(move |state| change_op(state, &owner, &id, expected, mutation))
                .await?;
            if let Some(body) = target_body {
                let _ = body.take();
            }
            Ok(snapshot)
        }
    }

    fn request_cancel(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> impl Future<Output = Out<Snapshot>> + Send {
        let (owner, id) = (owner.clone(), id.clone());
        self.dispatch(move |state| cancel_op(state, &owner, &id))
    }

    fn next(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        after: Cursor,
    ) -> impl Future<Output = Out<Option<(Cursor, Observation)>>> + Send {
        let (owner, id) = (owner.clone(), id.clone());
        self.read_state(move |tables| map_infallible(tables.next_observation(&owner, &id, after)))
    }

    fn pending(
        &self,
        owner: &Owner,
        bound: NonZeroUsize,
    ) -> impl Future<Output = Out<Vec<(ExecutionId, Snapshot)>>> + Send {
        let owner = owner.clone();
        self.read_state(move |tables| map_infallible(tables.pending_records(&owner, bound)))
    }
}
