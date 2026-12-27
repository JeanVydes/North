//! Versioned owner, snapshot, observation, and slot serialization for [`super::PersistentMemory`].

use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

use north_runtime::{
    Cursor, EncodedResult, Observation, Outcome, Owner, PrincipalId, ResultContract,
    RetentionPolicy, Revision, ScopeId, Snapshot, State, StoreError,
};
use serde::{Deserialize, Serialize};

use super::super::result;

pub(super) const FORMAT_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PersistedOwner {
    pub(super) principal: String,
    pub(super) scope: String,
}

impl PersistedOwner {
    pub(super) fn from_domain(owner: &Owner) -> Self {
        Self {
            principal: owner.principal().as_str().to_owned(),
            scope: owner.scope().as_str().to_owned(),
        }
    }

    pub(super) fn to_domain(&self) -> Result<Owner, StoreError<()>> {
        let principal =
            PrincipalId::new(self.principal.clone()).map_err(|_| StoreError::Corrupt)?;
        let scope = ScopeId::new(self.scope.clone()).map_err(|_| StoreError::Corrupt)?;
        Ok(Owner::new(principal, scope))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PersistedSnapshot {
    revision: u64,
    cursor: u64,
    state: PersistedState,
    usage_json: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum PersistedState {
    Admitted,
    Active,
    Cancelling,
    Terminal { outcome: PersistedOutcome },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PersistedOutcome {
    Completed,
    Failed,
    Cancelled,
    Indeterminate,
}

impl From<Outcome> for PersistedOutcome {
    fn from(value: Outcome) -> Self {
        match value {
            Outcome::Completed => Self::Completed,
            Outcome::Failed => Self::Failed,
            Outcome::Cancelled => Self::Cancelled,
            Outcome::Indeterminate => Self::Indeterminate,
        }
    }
}

impl From<PersistedOutcome> for Outcome {
    fn from(value: PersistedOutcome) -> Self {
        match value {
            PersistedOutcome::Completed => Self::Completed,
            PersistedOutcome::Failed => Self::Failed,
            PersistedOutcome::Cancelled => Self::Cancelled,
            PersistedOutcome::Indeterminate => Self::Indeterminate,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum PersistedObservation {
    Started,
    Inference { event_json: String },
    Terminal { outcome: PersistedOutcome },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum PersistedSlot {
    Vacant,
    Reserved,
    Ready {
        settled_unix_ms: u64,
        contract_name: String,
        contract_version: u32,
        reservation: usize,
        bytes: Vec<u8>,
    },
    Expired,
}

pub(super) fn encode_snapshot(snapshot: &Snapshot) -> Result<PersistedSnapshot, StoreError<()>> {
    let usage_bytes = north_record_codec::encode::<_, ()>(snapshot.usage())?;
    let usage_json = String::from_utf8(usage_bytes).map_err(|_| StoreError::Corrupt)?;
    let state = match snapshot.state() {
        State::Admitted => PersistedState::Admitted,
        State::Active => PersistedState::Active,
        State::Cancelling => PersistedState::Cancelling,
        State::Terminal(outcome) => PersistedState::Terminal {
            outcome: outcome.into(),
        },
    };
    Ok(PersistedSnapshot {
        revision: snapshot.revision().get(),
        cursor: snapshot.cursor().get(),
        state,
        usage_json,
    })
}

pub(super) fn decode_snapshot(raw: &PersistedSnapshot) -> Result<Snapshot, StoreError<()>> {
    let usage = north_record_codec::decode::<_, ()>(raw.usage_json.as_bytes())?;
    let state = match raw.state {
        PersistedState::Admitted => State::Admitted,
        PersistedState::Active => State::Active,
        PersistedState::Cancelling => State::Cancelling,
        PersistedState::Terminal { outcome } => State::Terminal(outcome.into()),
    };
    Snapshot::restore(
        Revision::new(raw.revision),
        Cursor::new(raw.cursor),
        state,
        usage,
    )
    .map_err(|_| StoreError::Corrupt)
}

pub(super) fn encode_obs(obs: &Observation) -> Result<PersistedObservation, StoreError<()>> {
    Ok(match obs {
        Observation::Started => PersistedObservation::Started,
        Observation::Inference(event) => {
            let bytes = north_record_codec::prepare_event::<()>(event)?;
            PersistedObservation::Inference {
                event_json: String::from_utf8(bytes).map_err(|_| StoreError::Corrupt)?,
            }
        }
        Observation::Terminal(outcome) => PersistedObservation::Terminal {
            outcome: (*outcome).into(),
        },
    })
}

pub(super) fn decode_obs(raw: &PersistedObservation) -> Result<Observation, StoreError<()>> {
    Ok(match raw {
        PersistedObservation::Started => Observation::Started,
        PersistedObservation::Inference { event_json } => {
            let event = north_record_codec::decode_event::<()>(event_json.as_bytes())?;
            Observation::Inference(Box::new(event))
        }
        PersistedObservation::Terminal { outcome } => Observation::Terminal((*outcome).into()),
    })
}

pub(super) fn encode_slot(slot: &result::Slot) -> PersistedSlot {
    match slot {
        result::Slot::Vacant => PersistedSlot::Vacant,
        result::Slot::Reserved => PersistedSlot::Reserved,
        result::Slot::Expired => PersistedSlot::Expired,
        result::Slot::Ready {
            settled_unix_ms,
            body,
            ..
        } => PersistedSlot::Ready {
            settled_unix_ms: *settled_unix_ms,
            contract_name: body.contract().name().to_owned(),
            contract_version: body.contract().version().get(),
            reservation: body.reservation(),
            bytes: body.bytes().to_vec(),
        },
    }
}

pub(super) fn decode_slot(
    raw: &PersistedSlot,
    retention: Option<&RetentionPolicy>,
    now_unix_ms: u64,
) -> Result<result::Slot, StoreError<()>> {
    match raw {
        PersistedSlot::Vacant => Ok(result::Slot::Vacant),
        PersistedSlot::Reserved => Ok(result::Slot::Reserved),
        PersistedSlot::Expired => Ok(result::Slot::Expired),
        PersistedSlot::Ready {
            settled_unix_ms,
            contract_name,
            contract_version,
            reservation,
            bytes,
        } => {
            let policy = retention.ok_or(StoreError::Corrupt)?;
            let version = NonZeroU32::new(*contract_version).ok_or(StoreError::Corrupt)?;
            let contract = ResultContract::new(contract_name.clone(), version)
                .map_err(|_| StoreError::Corrupt)?;
            if &contract != policy.contract() || *reservation != policy.max_bytes().get() {
                return Err(StoreError::Corrupt);
            }
            if now_unix_ms < *settled_unix_ms {
                return Ok(result::Slot::Expired);
            }
            let elapsed = Duration::from_millis(now_unix_ms.saturating_sub(*settled_unix_ms));
            if elapsed >= policy.lifetime().duration() {
                return Ok(result::Slot::Expired);
            }
            let body = EncodedResult::from_persisted(contract, bytes, *reservation)
                .ok_or(StoreError::Corrupt)?;
            Ok(result::Slot::Ready {
                settled: Instant::now(),
                elapsed_offset: elapsed,
                settled_unix_ms: *settled_unix_ms,
                body,
            })
        }
    }
}
