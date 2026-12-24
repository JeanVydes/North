//! Session metadata helpers.
use super::{ResultOf, Tables};
use north_runtime::{Owner, SessionId, SessionKind, StoreError};

impl Tables {
    pub(super) fn session_agent_of(
        &self,
        owner: &Owner,
        session: &SessionId,
    ) -> ResultOf<Option<String>> {
        Ok(self
            .sessions
            .iter()
            .find(|e| &e.owner == owner && &e.id == session && e.open)
            .and_then(|e| e.agent.clone()))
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
    ) -> ResultOf<Option<SessionKind>> {
        Ok(self
            .sessions
            .iter()
            .find(|e| &e.owner == owner && &e.id == session && e.open)
            .and_then(|e| SessionKind::from_bound(&e.fingerprint)))
    }
}
