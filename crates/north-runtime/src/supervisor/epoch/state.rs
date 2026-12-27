//! In-memory state and RAII leases for [`super::GenerationCoordinator`].

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{AdmissionGeneration, ExecutionId, GenerationWatermarks, RequestKey, SessionId};

use super::{GenerationCoordinator, GenerationPolicy};

const MAX_HYDRATED_SEALED: u64 = 4096;

pub(super) struct ScopeEpoch {
    pub(super) current: AdmissionGeneration,
    pub(super) admissions_in_gen: usize,
    pub(super) retained_bytes_in_gen: usize,
    pub(super) opened_at: Instant,
    pub(super) age_offset: Duration,
    pub(super) sealed_unretired: Vec<AdmissionGeneration>,
    pub(super) in_flight: HashMap<AdmissionGeneration, usize>,
}

impl ScopeEpoch {
    pub(super) fn new(
        current: AdmissionGeneration,
        sealed_unretired: Vec<AdmissionGeneration>,
    ) -> Self {
        Self {
            current,
            admissions_in_gen: 0,
            retained_bytes_in_gen: 0,
            opened_at: Instant::now(),
            age_offset: Duration::ZERO,
            sealed_unretired,
            in_flight: HashMap::new(),
        }
    }

    pub(super) fn hydrated(
        current: AdmissionGeneration,
        sealed_unretired: Vec<AdmissionGeneration>,
        admissions_in_gen: usize,
        retained_bytes_in_gen: usize,
        opened_age_ms: u64,
    ) -> Self {
        Self {
            current,
            admissions_in_gen,
            retained_bytes_in_gen,
            opened_at: Instant::now(),
            age_offset: Duration::from_millis(opened_age_ms),
            sealed_unretired,
            in_flight: HashMap::new(),
        }
    }

    pub(super) fn pin(&mut self, generation: AdmissionGeneration) {
        let entry = self.in_flight.entry(generation).or_insert(0);
        *entry = entry.saturating_add(1);
    }

    pub(super) fn unpin(&mut self, generation: AdmissionGeneration) {
        if let Some(count) = self.in_flight.get_mut(&generation) {
            if *count <= 1 {
                self.in_flight.remove(&generation);
            } else {
                *count = count.saturating_sub(1);
            }
        }
    }

    pub(super) fn should_rotate(
        &self,
        max_admissions: usize,
        policy: &GenerationPolicy,
        now: Instant,
    ) -> bool {
        if self.admissions_in_gen >= max_admissions {
            return true;
        }
        if let Some(limit) = policy.max_retained_bytes_per_generation
            && self.retained_bytes_in_gen >= limit.get()
        {
            return true;
        }
        if let Some(max_age) = policy.max_generation_age {
            let elapsed = self.age_offset.saturating_add(
                now.checked_duration_since(self.opened_at)
                    .unwrap_or_default(),
            );
            if elapsed >= max_age {
                return true;
            }
        }
        false
    }

    pub(super) fn rotate(&mut self) -> Result<AdmissionGeneration, ()> {
        let next = self.current.next().ok_or(())?;
        self.sealed_unretired.push(self.current);
        self.current = next;
        self.admissions_in_gen = 0;
        self.retained_bytes_in_gen = 0;
        self.opened_at = Instant::now();
        self.age_offset = Duration::ZERO;
        Ok(next)
    }

    pub(super) fn reclaim_candidates(&self) -> Vec<AdmissionGeneration> {
        let mut eligible = Vec::new();
        for &generation in &self.sealed_unretired {
            if self.in_flight.get(&generation).copied().unwrap_or(0) > 0 {
                break;
            }
            if let Some(floor) = generation.next() {
                eligible.push(floor);
            }
        }
        eligible.reverse();
        eligible
    }
}

pub(super) struct EpochState {
    pub(super) session_gen: AdmissionGeneration,
    pub(super) closed_in_gen: usize,
    pub(super) sealed_closed: Vec<AdmissionGeneration>,
    pub(super) open_session_keys: HashMap<RequestKey, (SessionId, AdmissionGeneration)>,
    pub(super) open_session_gens: HashMap<SessionId, AdmissionGeneration>,
    pub(super) sessionless: ScopeEpoch,
    pub(super) sessions: HashMap<SessionId, ScopeEpoch>,
    pub(super) observation_pins: HashMap<ExecutionId, (Option<SessionId>, AdmissionGeneration)>,
}

impl EpochState {
    pub(super) fn from_watermarks(watermarks: Option<GenerationWatermarks>) -> Self {
        let wm = watermarks.unwrap_or_default();
        let sess_floor = wm.scope_floor.max(wm.closed_floor);
        let session_gen = sess_floor.max(wm.highest_session_generation);
        let sealed_closed = sealed_range(sess_floor, session_gen);
        let sl_floor = wm.scope_floor.max(wm.sessionless_floor);
        let sl_current = sl_floor.max(wm.highest_sessionless_generation);
        let sl_is_highest = sl_current == wm.highest_sessionless_generation;
        let sessionless = if sl_is_highest {
            ScopeEpoch::hydrated(
                sl_current,
                sealed_range(sl_floor, sl_current),
                wm.sessionless_admissions_in_highest,
                wm.sessionless_retained_bytes_in_highest,
                wm.sessionless_opened_age_ms,
            )
        } else {
            ScopeEpoch::new(sl_current, sealed_range(sl_floor, sl_current))
        };
        let mut sessions = HashMap::new();
        let mut open_session_keys = HashMap::new();
        let mut open_session_gens = HashMap::new();
        for sw in wm.sessions {
            open_session_keys.insert(sw.key, (sw.id.clone(), sw.creation_generation));
            open_session_gens.insert(sw.id.clone(), sw.creation_generation);
            let start = wm.scope_floor.max(sw.generation_floor);
            let current = start.max(sw.highest_generation);
            let is_highest = current == sw.highest_generation;
            let epoch = if is_highest {
                ScopeEpoch::hydrated(
                    current,
                    sealed_range(start, current),
                    sw.admissions_in_highest,
                    sw.retained_bytes_in_highest,
                    sw.opened_age_ms,
                )
            } else {
                ScopeEpoch::new(current, sealed_range(start, current))
            };
            sessions.insert(sw.id, epoch);
        }
        let closed_in_gen = if session_gen == wm.highest_session_generation {
            wm.closed_in_highest_session_generation
        } else {
            0
        };
        let mut state = Self {
            session_gen,
            closed_in_gen,
            sealed_closed,
            open_session_keys,
            open_session_gens,
            sessionless,
            sessions,
            observation_pins: HashMap::new(),
        };
        for (session, exec_id, generation) in wm.unacknowledged_observations {
            state.scope_mut(session.as_ref()).pin(generation);
            state
                .observation_pins
                .insert(exec_id, (session, generation));
        }
        state
    }

    pub(super) fn scope_mut(&mut self, session: Option<&SessionId>) -> &mut ScopeEpoch {
        match session {
            Some(id) => self
                .sessions
                .entry(id.clone())
                .or_insert_with(|| ScopeEpoch::new(self.session_gen, Vec::new())),
            None => &mut self.sessionless,
        }
    }
}

pub(super) fn sealed_range(
    floor: AdmissionGeneration,
    current: AdmissionGeneration,
) -> Vec<AdmissionGeneration> {
    if current <= floor {
        return Vec::new();
    }
    let span = current.get().saturating_sub(floor.get());
    let start = if span > MAX_HYDRATED_SEALED {
        current.get().saturating_sub(MAX_HYDRATED_SEALED)
    } else {
        floor.get()
    };
    (start..current.get())
        .map(AdmissionGeneration::new)
        .collect()
}

/// RAII pin preventing retirement of an admission generation while dispatch/execution runs.
pub(crate) struct AdmissionLease {
    pub(super) coordinator: Arc<GenerationCoordinator>,
    pub(super) session: Option<SessionId>,
    pub(super) generation: AdmissionGeneration,
}

impl AdmissionLease {
    pub(crate) const fn generation(&self) -> AdmissionGeneration {
        self.generation
    }
}

impl Drop for AdmissionLease {
    fn drop(&mut self) {
        if let Ok(mut state) = self.coordinator.state.lock() {
            state
                .scope_mut(self.session.as_ref())
                .unpin(self.generation);
        }
    }
}
