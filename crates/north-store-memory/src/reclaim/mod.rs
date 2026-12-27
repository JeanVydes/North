//! Bounded monotonic generation floors and guarded reclamation for [`super::Memory`].
mod retire;

use north_runtime::{
    AdmissionGeneration, Fingerprint, Owner, RequestKey, SessionId, StoreError, Submission,
};

use super::{MAX_SESSIONS, ResultOf, Session, Tables};

pub(super) const MAX_SCOPES: usize = 256;

#[derive(Clone)]
pub(super) struct ScopeWatermark {
    pub(super) owner: Owner,
    pub(super) scope_floor: AdmissionGeneration,
    pub(super) closed_floor: AdmissionGeneration,
    pub(super) sessionless_floor: AdmissionGeneration,
}

impl ScopeWatermark {
    const fn new(owner: Owner) -> Self {
        Self {
            owner,
            scope_floor: AdmissionGeneration::INITIAL,
            closed_floor: AdmissionGeneration::INITIAL,
            sessionless_floor: AdmissionGeneration::INITIAL,
        }
    }
}

impl Tables {
    pub(super) fn generation_watermarks(
        &self,
        owner: &Owner,
    ) -> north_runtime::GenerationWatermarks {
        let (scope_floor, closed_floor, sessionless_floor) = self.floors(owner);
        let highest_session_generation = self
            .sessions
            .iter()
            .filter(|s| &s.owner == owner)
            .map(|s| s.generation)
            .max()
            .unwrap_or(AdmissionGeneration::INITIAL);
        let highest_sessionless_generation = self
            .executions
            .iter()
            .filter(|e| &e.owner == owner && e.session.is_none())
            .map(|e| e.generation)
            .chain(
                self.tombstones
                    .iter()
                    .filter(|t| &t.owner == owner && t.session.is_none())
                    .map(|t| t.generation),
            )
            .max()
            .unwrap_or(AdmissionGeneration::INITIAL);
        let sessions = self
            .sessions
            .iter()
            .filter(|s| &s.owner == owner && s.open)
            .map(|s| {
                let highest = self
                    .executions
                    .iter()
                    .filter(|e| &e.owner == owner && e.session.as_ref() == Some(&s.id))
                    .map(|e| e.generation)
                    .chain(
                        self.tombstones
                            .iter()
                            .filter(|t| &t.owner == owner && t.session.as_ref() == Some(&s.id))
                            .map(|t| t.generation),
                    )
                    .max()
                    .unwrap_or(s.generation);
                (
                    s.id.clone(),
                    s.generation.max(s.generation_floor),
                    highest.max(s.generation),
                )
            })
            .collect();
        north_runtime::GenerationWatermarks {
            scope_floor,
            closed_floor,
            sessionless_floor,
            highest_session_generation,
            highest_sessionless_generation,
            sessions,
        }
    }

    fn floors(
        &self,
        owner: &Owner,
    ) -> (
        AdmissionGeneration,
        AdmissionGeneration,
        AdmissionGeneration,
    ) {
        self.scopes.iter().find(|w| &w.owner == owner).map_or(
            (
                AdmissionGeneration::INITIAL,
                AdmissionGeneration::INITIAL,
                AdmissionGeneration::INITIAL,
            ),
            |w| (w.scope_floor, w.closed_floor, w.sessionless_floor),
        )
    }

    fn watermark_mut(&mut self, owner: &Owner) -> ResultOf<&mut ScopeWatermark> {
        if let Some(pos) = self.scopes.iter().position(|w| &w.owner == owner) {
            return self.scopes.get_mut(pos).ok_or(StoreError::Corrupt);
        }
        if self.scopes.len() >= MAX_SCOPES {
            return Err(StoreError::Limit);
        }
        self.scopes.try_reserve(1).map_err(|_| StoreError::Limit)?;
        self.scopes.push(ScopeWatermark::new(owner.clone()));
        self.scopes.last_mut().ok_or(StoreError::Corrupt)
    }

    fn has_record_at_or_above(
        &self,
        owner: &Owner,
        session: &SessionId,
        floor: AdmissionGeneration,
    ) -> bool {
        let newer_exec = self.executions.iter().any(|e| {
            &e.owner == owner && e.session.as_ref() == Some(session) && e.generation >= floor
        });
        let newer_tomb = self.tombstones.iter().any(|t| {
            &t.owner == owner && t.session.as_ref() == Some(session) && t.generation >= floor
        });
        newer_exec || newer_tomb
    }

    pub(super) fn check_submission_floor(
        &self,
        owner: &Owner,
        request: &Submission,
    ) -> ResultOf<()> {
        let (scope_floor, closed_floor, sessionless_floor) = self.floors(owner);
        let generation = request.generation();
        if generation < scope_floor {
            return Err(StoreError::Retired);
        }
        match request.session() {
            Some(sid) => {
                if let Some(session) = self
                    .sessions
                    .iter()
                    .find(|s| &s.owner == owner && &s.id == sid)
                {
                    if generation < session.generation.max(session.generation_floor) {
                        return Err(StoreError::Retired);
                    }
                    if !session.open {
                        return Err(StoreError::Missing);
                    }
                } else if generation < closed_floor {
                    return Err(StoreError::Retired);
                } else {
                    return Err(StoreError::Missing);
                }
            }
            None if generation < sessionless_floor => return Err(StoreError::Retired),
            None => {}
        }
        Ok(())
    }

    pub(super) fn check_create_floor(
        &self,
        owner: &Owner,
        generation: AdmissionGeneration,
    ) -> ResultOf<()> {
        if generation < self.floors(owner).0 {
            return Err(StoreError::Retired);
        }
        Ok(())
    }

    pub(super) fn check_new_session_floor(
        &self,
        owner: &Owner,
        generation: AdmissionGeneration,
    ) -> ResultOf<()> {
        let (scope_floor, closed_floor, _) = self.floors(owner);
        if generation < scope_floor.max(closed_floor) {
            return Err(StoreError::Retired);
        }
        Ok(())
    }

    pub(super) fn create_in_generation_record(
        &mut self,
        owner: &Owner,
        key: &RequestKey,
        fingerprint: &Fingerprint,
        session: &SessionId,
        generation: AdmissionGeneration,
    ) -> ResultOf<SessionId> {
        self.check_create_floor(owner, generation)?;
        if let Some(s) = self
            .sessions
            .iter()
            .find(|s| &s.owner == owner && &s.key == key)
        {
            return if s.open && &s.fingerprint == fingerprint && s.generation == generation {
                Ok(s.id.clone())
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
            agent: None,
            generation,
            generation_floor: generation,
        });
        Ok(session.clone())
    }
}
