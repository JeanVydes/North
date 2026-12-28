//! Persisted session, retention, record, tombstone, and full-table codecs.

use std::num::{NonZeroU32, NonZeroU64};

use north_runtime::{
    AdmissionGeneration, Cursor, ExecutionId, Fingerprint, RequestKey, ResultContract,
    ResultLifetime, RetentionPolicy, SessionId, StoreError,
};
use serde::{Deserialize, Serialize};

use super::super::{Record, Session, Tables, Tombstone, reclaim::ScopeWatermark};
use super::codec::{
    PersistedObservation, PersistedOutcome, PersistedOwner, PersistedSlot, PersistedSnapshot,
    decode_obs, decode_slot, decode_snapshot, encode_obs, encode_slot, encode_snapshot,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PersistedSession {
    owner: PersistedOwner,
    id: String,
    key: String,
    fingerprint: String,
    open: bool,
    policy: Option<String>,
    generation: u64,
    generation_floor: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersistedRetention {
    contract_name: String,
    contract_version: u32,
    sessioned: bool,
    ttl_ms: u64,
    max_bytes: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PersistedRecord {
    owner: PersistedOwner,
    id: String,
    session: Option<String>,
    key: String,
    fingerprint: String,
    generation: u64,
    value: PersistedSnapshot,
    retention: Option<PersistedRetention>,
    output: PersistedSlot,
    events: Vec<(u64, PersistedObservation)>,
    native_bytes: usize,
    native_count: usize,
    admitted_unix_ms: u64,
    observation_ack_pending: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersistedTombstone {
    owner: PersistedOwner,
    id: String,
    session: Option<String>,
    key: String,
    fingerprint: String,
    generation: u64,
    retention: Option<PersistedRetention>,
    outcome: Option<PersistedOutcome>,
    admitted_unix_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersistedScope {
    owner: PersistedOwner,
    scope_floor: u64,
    closed_floor: u64,
    sessionless_floor: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PersistedTables {
    sessions: Vec<PersistedSession>,
    executions: Vec<PersistedRecord>,
    tombstones: Vec<PersistedTombstone>,
    scopes: Vec<PersistedScope>,
}

pub(super) fn encode_session(s: &Session) -> PersistedSession {
    PersistedSession {
        owner: PersistedOwner::from_domain(&s.owner),
        id: s.id.as_str().to_owned(),
        key: s.key.as_str().to_owned(),
        fingerprint: s.fingerprint.as_str().to_owned(),
        open: s.open,
        policy: s
            .policy
            .as_ref()
            .map(north_runtime::SessionAgentBinding::encode),
        generation: s.generation.get(),
        generation_floor: s.generation_floor.get(),
    }
}

pub(super) fn decode_session(raw: &PersistedSession) -> Result<Session, StoreError<()>> {
    let policy = raw
        .policy
        .as_deref()
        .map(north_runtime::SessionAgentBinding::decode)
        .transpose()
        .map_err(|_| StoreError::Corrupt)?;
    Ok(Session {
        owner: raw.owner.to_domain()?,
        id: SessionId::new(raw.id.clone()).map_err(|_| StoreError::Corrupt)?,
        key: RequestKey::new(raw.key.clone()).map_err(|_| StoreError::Corrupt)?,
        fingerprint: Fingerprint::new(raw.fingerprint.clone()).map_err(|_| StoreError::Corrupt)?,
        open: raw.open,
        policy,
        generation: AdmissionGeneration::new(raw.generation),
        generation_floor: AdmissionGeneration::new(raw.generation_floor),
    })
}

fn encode_retention(policy: &RetentionPolicy) -> PersistedRetention {
    PersistedRetention {
        contract_name: policy.contract().name().to_owned(),
        contract_version: policy.contract().version().get(),
        sessioned: matches!(policy.lifetime(), ResultLifetime::ElapsedOrSessionClose(_)),
        ttl_ms: match policy.lifetime() {
            ResultLifetime::Elapsed(ms) | ResultLifetime::ElapsedOrSessionClose(ms) => ms.get(),
        },
        max_bytes: policy.max_bytes().get(),
    }
}

fn decode_retention(raw: &PersistedRetention) -> Result<RetentionPolicy, StoreError<()>> {
    let version = NonZeroU32::new(raw.contract_version).ok_or(StoreError::Corrupt)?;
    let contract =
        ResultContract::new(raw.contract_name.clone(), version).map_err(|_| StoreError::Corrupt)?;
    let ttl = NonZeroU64::new(raw.ttl_ms).ok_or(StoreError::Corrupt)?;
    let lifetime = if raw.sessioned {
        ResultLifetime::ElapsedOrSessionClose(ttl)
    } else {
        ResultLifetime::Elapsed(ttl)
    };
    let max_bytes = std::num::NonZeroUsize::new(raw.max_bytes).ok_or(StoreError::Corrupt)?;
    Ok(RetentionPolicy::new(contract, lifetime, max_bytes))
}

pub(super) fn encode_record(r: &Record) -> Result<PersistedRecord, StoreError<()>> {
    let mut events = Vec::new();
    for (cursor, obs) in &r.events {
        events.push((cursor.get(), encode_obs(obs)?));
    }
    Ok(PersistedRecord {
        owner: PersistedOwner::from_domain(&r.owner),
        id: r.id.as_str().to_owned(),
        session: r.session.as_ref().map(|s| s.as_str().to_owned()),
        key: r.key.as_str().to_owned(),
        fingerprint: r.fingerprint.as_str().to_owned(),
        generation: r.generation.get(),
        value: encode_snapshot(&r.value)?,
        retention: r.retention.as_ref().map(encode_retention),
        output: encode_slot(&r.output),
        events,
        native_bytes: r.native_bytes,
        native_count: r.native_count,
        admitted_unix_ms: r.admitted_unix_ms,
        observation_ack_pending: r.observation_ack_pending,
    })
}

pub(super) fn decode_record(
    raw: &PersistedRecord,
    now_unix_ms: u64,
) -> Result<Record, StoreError<()>> {
    let retention = raw.retention.as_ref().map(decode_retention).transpose()?;
    let output = decode_slot(&raw.output, retention.as_ref(), now_unix_ms)?;
    let mut events = Vec::new();
    if retention.is_some() {
        events
            .try_reserve_exact(raw.events.len().max(2))
            .map_err(|_| StoreError::Limit)?;
    }
    for (cursor, obs) in &raw.events {
        events.push((Cursor::new(*cursor), decode_obs(obs)?));
    }
    Ok(Record {
        owner: raw.owner.to_domain()?,
        id: ExecutionId::new(raw.id.clone()).map_err(|_| StoreError::Corrupt)?,
        session: raw
            .session
            .as_ref()
            .map(|s| SessionId::new(s.clone()).map_err(|_| StoreError::Corrupt))
            .transpose()?,
        key: RequestKey::new(raw.key.clone()).map_err(|_| StoreError::Corrupt)?,
        fingerprint: Fingerprint::new(raw.fingerprint.clone()).map_err(|_| StoreError::Corrupt)?,
        generation: AdmissionGeneration::new(raw.generation),
        value: decode_snapshot(&raw.value)?,
        retention,
        output,
        events,
        native_bytes: raw.native_bytes,
        native_count: raw.native_count,
        admitted_unix_ms: raw.admitted_unix_ms,
        observation_ack_pending: raw.observation_ack_pending,
    })
}

pub(super) fn encode_tables(tables: &Tables) -> Result<PersistedTables, StoreError<()>> {
    let sessions = tables.sessions.iter().map(encode_session).collect();
    let mut executions = Vec::new();
    for record in &tables.executions {
        executions.push(encode_record(record)?);
    }
    let tombstones = tables
        .tombstones
        .iter()
        .map(|t| PersistedTombstone {
            owner: PersistedOwner::from_domain(&t.owner),
            id: t.id.as_str().to_owned(),
            session: t.session.as_ref().map(|s| s.as_str().to_owned()),
            key: t.key.as_str().to_owned(),
            fingerprint: t.fingerprint.as_str().to_owned(),
            generation: t.generation.get(),
            retention: t.retention.as_ref().map(encode_retention),
            outcome: t.outcome.map(Into::into),
            admitted_unix_ms: t.admitted_unix_ms,
        })
        .collect();
    let scopes = tables
        .scopes
        .iter()
        .map(|w| PersistedScope {
            owner: PersistedOwner::from_domain(&w.owner),
            scope_floor: w.scope_floor.get(),
            closed_floor: w.closed_floor.get(),
            sessionless_floor: w.sessionless_floor.get(),
        })
        .collect();
    Ok(PersistedTables {
        sessions,
        executions,
        tombstones,
        scopes,
    })
}

pub(super) fn decode_tables(
    raw: &PersistedTables,
    now_unix_ms: u64,
) -> Result<Tables, StoreError<()>> {
    let mut sessions = Vec::new();
    for s in &raw.sessions {
        sessions.push(decode_session(s)?);
    }
    let mut executions = Vec::new();
    for r in &raw.executions {
        executions.push(decode_record(r, now_unix_ms)?);
    }
    let mut tombstones = Vec::new();
    for t in &raw.tombstones {
        tombstones.push(Tombstone {
            owner: t.owner.to_domain()?,
            id: ExecutionId::new(t.id.clone()).map_err(|_| StoreError::Corrupt)?,
            session: t
                .session
                .as_ref()
                .map(|s| SessionId::new(s.clone()).map_err(|_| StoreError::Corrupt))
                .transpose()?,
            key: RequestKey::new(t.key.clone()).map_err(|_| StoreError::Corrupt)?,
            fingerprint: Fingerprint::new(t.fingerprint.clone())
                .map_err(|_| StoreError::Corrupt)?,
            generation: AdmissionGeneration::new(t.generation),
            retention: t.retention.as_ref().map(decode_retention).transpose()?,
            outcome: t.outcome.map(Into::into),
            admitted_unix_ms: t.admitted_unix_ms,
        });
    }
    let mut scopes = Vec::new();
    for w in &raw.scopes {
        scopes.push(ScopeWatermark {
            owner: w.owner.to_domain()?,
            scope_floor: AdmissionGeneration::new(w.scope_floor),
            closed_floor: AdmissionGeneration::new(w.closed_floor),
            sessionless_floor: AdmissionGeneration::new(w.sessionless_floor),
        });
    }
    Ok(Tables {
        sessions,
        executions,
        tombstones,
        scopes,
        result_limits: None,
    })
}
