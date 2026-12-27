//! Session metadata helpers.
use super::{MAX_SESSIONS, ResultOf, Session, Tables};
use north_runtime::{
    AdmissionGeneration, Fingerprint, Owner, RequestKey, SessionId, SessionKind, StoreError,
};

impl Tables {
    pub(super) fn create_with_agent_record(
        &mut self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
        agent: String,
        generation: AdmissionGeneration,
    ) -> ResultOf<SessionId> {
        self.check_create_floor(owner, generation)?;
        if let Some(s) = self
            .sessions
            .iter()
            .find(|s| &s.owner == owner && &s.key == key)
        {
            return if s.open && &s.fingerprint == fingerprint && s.generation == generation {
                match &s.agent {
                    Some(existing) if existing == &agent => Ok(s.id.clone()),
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
            agent: Some(agent),
            generation,
            generation_floor: AdmissionGeneration::INITIAL,
        });
        Ok(session.clone())
    }

    pub(super) fn session_agent_of(&self, owner: &Owner, session: &SessionId) -> Option<String> {
        self.sessions
            .iter()
            .find(|e| &e.owner == owner && &e.id == session && e.open)
            .and_then(|e| e.agent.clone())
    }

    pub(super) fn record_session_agent_for(
        &mut self,
        owner: &Owner,
        session: &SessionId,
        agent: String,
    ) -> ResultOf<()> {
        let e = self
            .sessions
            .iter_mut()
            .find(|e| &e.owner == owner && &e.id == session && e.open)
            .ok_or(StoreError::Missing)?;
        match &e.agent {
            Some(existing) if existing == &agent => Ok(()),
            Some(_) => Err(StoreError::Conflict),
            None => {
                e.agent = Some(agent);
                Ok(())
            }
        }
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
