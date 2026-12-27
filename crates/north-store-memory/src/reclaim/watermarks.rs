//! Hydrated generation watermark queries for [`super::super::Tables`].

use north_runtime::{
    AdmissionGeneration, GenerationWatermarks, Owner, SessionId, SessionWatermark,
};

use super::super::Tables;

impl Tables {
    pub(crate) fn generation_watermarks(&self, owner: &Owner) -> GenerationWatermarks {
        let now_ms = super::super::result::unix_now_ms();
        let (scope_floor, closed_floor, sessionless_floor) = self.floors(owner);
        let highest_session_generation = self
            .sessions
            .iter()
            .filter(|s| &s.owner == owner)
            .map(|s| s.generation)
            .max()
            .unwrap_or(AdmissionGeneration::INITIAL);
        let closed_in_highest_session_generation = self
            .sessions
            .iter()
            .filter(|s| &s.owner == owner && !s.open && s.generation == highest_session_generation)
            .count();
        let highest_sessionless_generation = self.highest_gen(owner, None);
        let (sl_adm, sl_bytes, sl_age) =
            self.gen_metrics(owner, None, highest_sessionless_generation, now_ms);
        let sessions = self
            .sessions
            .iter()
            .filter(|s| &s.owner == owner && s.open)
            .map(|s| {
                let highest = self.highest_gen(owner, Some(&s.id)).max(s.generation);
                let (admissions, retained_bytes, opened_age_ms) =
                    self.gen_metrics(owner, Some(&s.id), highest, now_ms);
                SessionWatermark {
                    id: s.id.clone(),
                    key: s.key.clone(),
                    creation_generation: s.generation,
                    generation_floor: s.generation.max(s.generation_floor),
                    highest_generation: highest,
                    admissions_in_highest: admissions,
                    retained_bytes_in_highest: retained_bytes,
                    opened_age_ms,
                }
            })
            .collect();
        let unacknowledged_observations = self
            .executions
            .iter()
            .filter(|e| &e.owner == owner && e.observation_ack_pending)
            .map(|e| (e.session.clone(), e.id.clone(), e.generation))
            .collect();
        GenerationWatermarks {
            scope_floor,
            closed_floor,
            sessionless_floor,
            highest_session_generation,
            closed_in_highest_session_generation,
            highest_sessionless_generation,
            sessionless_admissions_in_highest: sl_adm,
            sessionless_retained_bytes_in_highest: sl_bytes,
            sessionless_opened_age_ms: sl_age,
            sessions,
            unacknowledged_observations,
        }
    }

    fn highest_gen(&self, owner: &Owner, session: Option<&SessionId>) -> AdmissionGeneration {
        self.executions
            .iter()
            .filter(|e| &e.owner == owner && e.session.as_ref() == session)
            .map(|e| e.generation)
            .chain(
                self.tombstones
                    .iter()
                    .filter(|t| &t.owner == owner && t.session.as_ref() == session)
                    .map(|t| t.generation),
            )
            .max()
            .unwrap_or(AdmissionGeneration::INITIAL)
    }

    fn gen_metrics(
        &self,
        owner: &Owner,
        session: Option<&SessionId>,
        generation: AdmissionGeneration,
        now_ms: u64,
    ) -> (usize, usize, u64) {
        let mut admissions = 0usize;
        let mut retained_bytes = 0usize;
        let mut earliest_ms: Option<u64> = None;
        for e in self.executions.iter().filter(|e| {
            &e.owner == owner && e.session.as_ref() == session && e.generation == generation
        }) {
            admissions = admissions.saturating_add(1);
            if let Some(policy) = e.retention.as_ref() {
                retained_bytes = retained_bytes.saturating_add(policy.max_bytes().get());
            }
            if e.admitted_unix_ms > 0 {
                earliest_ms =
                    Some(earliest_ms.map_or(e.admitted_unix_ms, |m| m.min(e.admitted_unix_ms)));
            }
        }
        for t in self.tombstones.iter().filter(|t| {
            &t.owner == owner && t.session.as_ref() == session && t.generation == generation
        }) {
            admissions = admissions.saturating_add(1);
            if let Some(policy) = t.retention.as_ref() {
                retained_bytes = retained_bytes.saturating_add(policy.max_bytes().get());
            }
            if t.admitted_unix_ms > 0 {
                earliest_ms =
                    Some(earliest_ms.map_or(t.admitted_unix_ms, |m| m.min(t.admitted_unix_ms)));
            }
        }
        let age_ms = earliest_ms.map_or(0, |start| now_ms.saturating_sub(start));
        (admissions, retained_bytes, age_ms)
    }
}
