//! Session metadata helpers.
use super::{MAX_SESSIONS, ResultOf, Session, Tables};
use north_runtime::{
    AdmissionGeneration, Fingerprint, Owner, RequestKey, SessionAgentBinding, SessionId,
    SessionKind, StoreError,
};

impl Tables {
    pub(super) fn create_with_policy_record(
        &mut self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
        policy: SessionAgentBinding,
        generation: AdmissionGeneration,
    ) -> ResultOf<SessionId> {
        policy.validate().map_err(|_| StoreError::Conflict)?;
        self.check_create_floor(owner, generation)?;
        if let Some(s) = self
            .sessions
            .iter()
            .find(|s| &s.owner == owner && &s.key == key)
        {
            return if s.open && &s.fingerprint == fingerprint && s.generation == generation {
                match &s.policy {
                    Some(existing) if existing == &policy => Ok(s.id.clone()),
                    Some(_) | None => Err(StoreError::Conflict),
                }
            } else {
                Err(StoreError::Conflict)
            };
        }
        self.check_new_session_floor(owner, generation)?;
        if self
            .sessions
            .iter()
            .any(|s| &s.owner == owner && &s.id == session)
        {
            return Err(StoreError::Conflict);
        }
        if self.sessions.len() >= MAX_SESSIONS {
            return Err(StoreError::Limit);
        }
        self.sessions.push(Session {
            owner: owner.clone(),
            key: key.clone(),
            fingerprint: fingerprint.clone(),
            id: session.clone(),
            open: true,
            policy: Some(policy),
            generation,
            generation_floor: generation,
        });
        Ok(session.clone())
    }

    pub(super) fn session_agent_policy_of(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> Option<SessionAgentBinding> {
        self.sessions
            .iter()
            .find(|e| &e.owner == owner && &e.id == session && e.open)
            .and_then(|e| e.policy.clone())
    }

    pub(super) fn session_kind_of(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> Option<SessionKind> {
        self.sessions
            .iter()
            .find(|e| &e.owner == owner && &e.id == session && e.open)
            .and_then(|e| SessionKind::from_bound(&e.fingerprint))
    }
}
