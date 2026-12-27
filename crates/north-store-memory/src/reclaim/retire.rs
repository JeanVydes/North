//! Atomic guarded epoch-retirement operations for [`super::super::Tables`].
use std::time::Instant;

use north_runtime::{AdmissionGeneration, Owner, SessionId, State, StoreError};

use super::super::{Record, ResultOf, Tables, result};

fn is_live_output(slot: &result::Slot) -> bool {
    matches!(slot, result::Slot::Reserved | result::Slot::Ready { .. })
}

fn removed_total(pairs: &[(usize, usize)]) -> ResultOf<usize> {
    let mut total = 0usize;
    for &(before, after) in pairs {
        let delta = before.checked_sub(after).ok_or(StoreError::Corrupt)?;
        total = total.checked_add(delta).ok_or(StoreError::Limit)?;
    }
    Ok(total)
}

fn guard_reclaimable(
    executions: &mut [Record],
    predicate: impl Fn(&Record) -> bool,
) -> ResultOf<()> {
    let now = Instant::now();
    for record in executions {
        if !predicate(record) {
            continue;
        }
        if let Some(policy) = record.retention.as_ref() {
            record.output.reclaim_elapsed(policy, now)?;
        }
        if !matches!(record.value.state(), State::Terminal(_))
            || is_live_output(&record.output)
            || record.observation_ack_pending
        {
            return Err(StoreError::Conflict);
        }
    }
    Ok(())
}

impl Tables {
    pub(crate) fn retire_session_generation(
        &mut self,
        owner: &Owner,
        session: &SessionId,
        new_floor: AdmissionGeneration,
    ) -> ResultOf<usize> {
        let pos = self
            .sessions
            .iter()
            .position(|s| &s.owner == owner && &s.id == session)
            .ok_or(StoreError::Missing)?;
        let session_floor = self
            .sessions
            .get(pos)
            .ok_or(StoreError::Corrupt)
            .map(|s| s.generation.max(s.generation_floor))?;
        if new_floor < session_floor {
            return Err(StoreError::Conflict);
        }
        guard_reclaimable(&mut self.executions, |e| {
            &e.owner == owner && e.session.as_ref() == Some(session) && e.generation < new_floor
        })?;
        let removed_e = self.executions.len();
        self.executions.retain(|e| {
            !(&e.owner == owner && e.session.as_ref() == Some(session) && e.generation < new_floor)
        });
        let removed_t = self.tombstones.len();
        self.tombstones.retain(|t| {
            !(&t.owner == owner && t.session.as_ref() == Some(session) && t.generation < new_floor)
        });
        if let Some(s) = self.sessions.get_mut(pos) {
            s.generation_floor = new_floor;
        }
        removed_total(&[
            (removed_e, self.executions.len()),
            (removed_t, self.tombstones.len()),
        ])
    }

    pub(crate) fn retire_sessionless_generation(
        &mut self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> ResultOf<usize> {
        if new_floor < self.floors(owner).2 {
            return Err(StoreError::Conflict);
        }
        guard_reclaimable(&mut self.executions, |e| {
            &e.owner == owner && e.session.is_none() && e.generation < new_floor
        })?;
        self.watermark_mut(owner)?.sessionless_floor = new_floor;
        let removed_e = self.executions.len();
        self.executions
            .retain(|e| !(&e.owner == owner && e.session.is_none() && e.generation < new_floor));
        let removed_t = self.tombstones.len();
        self.tombstones
            .retain(|t| !(&t.owner == owner && t.session.is_none() && t.generation < new_floor));
        removed_total(&[
            (removed_e, self.executions.len()),
            (removed_t, self.tombstones.len()),
        ])
    }

    pub(crate) fn retire_closed_sessions(
        &mut self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> ResultOf<usize> {
        if new_floor < self.floors(owner).1 {
            return Err(StoreError::Conflict);
        }
        let retiring: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|s| {
                &s.owner == owner
                    && !s.open
                    && s.generation < new_floor
                    && !self.has_record_at_or_above(owner, &s.id, new_floor)
            })
            .map(|s| s.id.clone())
            .collect();
        let max_candidate_floor = self
            .sessions
            .iter()
            .filter(|s| &s.owner == owner && retiring.contains(&s.id))
            .map(|s| s.generation.max(s.generation_floor))
            .max()
            .unwrap_or(AdmissionGeneration::INITIAL);
        if new_floor < self.floors(owner).1.max(max_candidate_floor) {
            return Err(StoreError::Conflict);
        }
        guard_reclaimable(&mut self.executions, |e| {
            &e.owner == owner && e.session.as_ref().is_some_and(|s| retiring.contains(s))
        })?;
        self.watermark_mut(owner)?.closed_floor = new_floor;
        let removed_s = self.sessions.len();
        self.sessions
            .retain(|s| !(&s.owner == owner && retiring.contains(&s.id)));
        let removed_e = self.executions.len();
        self.executions.retain(|e| {
            !(&e.owner == owner && e.session.as_ref().is_some_and(|s| retiring.contains(s)))
        });
        let removed_t = self.tombstones.len();
        self.tombstones.retain(|t| {
            !(&t.owner == owner && t.session.as_ref().is_some_and(|s| retiring.contains(s)))
        });
        removed_total(&[
            (removed_s, self.sessions.len()),
            (removed_e, self.executions.len()),
            (removed_t, self.tombstones.len()),
        ])
    }

    pub(crate) fn retire_scope(
        &mut self,
        owner: &Owner,
        new_floor: AdmissionGeneration,
    ) -> ResultOf<usize> {
        let (scope_floor, closed_floor, sessionless_floor) = self.floors(owner);
        let max_sess = self
            .sessions
            .iter()
            .filter(|s| &s.owner == owner)
            .map(|s| s.generation_floor)
            .max()
            .unwrap_or(AdmissionGeneration::INITIAL);
        if new_floor
            < scope_floor
                .max(closed_floor)
                .max(sessionless_floor)
                .max(max_sess)
        {
            return Err(StoreError::Conflict);
        }
        let orphaned = self.sessions.iter().any(|s| {
            &s.owner == owner
                && s.generation < new_floor
                && self.has_record_at_or_above(owner, &s.id, new_floor)
        });
        if orphaned {
            return Err(StoreError::Conflict);
        }
        guard_reclaimable(&mut self.executions, |e| {
            &e.owner == owner && e.generation < new_floor
        })?;
        let watermark = self.watermark_mut(owner)?;
        watermark.scope_floor = new_floor;
        watermark.closed_floor = watermark.closed_floor.max(new_floor);
        watermark.sessionless_floor = watermark.sessionless_floor.max(new_floor);
        let removed_s = self.sessions.len();
        self.sessions
            .retain(|s| !(&s.owner == owner && s.generation < new_floor));
        let removed_e = self.executions.len();
        self.executions
            .retain(|e| !(&e.owner == owner && e.generation < new_floor));
        let removed_t = self.tombstones.len();
        self.tombstones
            .retain(|t| !(&t.owner == owner && t.generation < new_floor));
        removed_total(&[
            (removed_s, self.sessions.len()),
            (removed_e, self.executions.len()),
            (removed_t, self.tombstones.len()),
        ])
    }
}
