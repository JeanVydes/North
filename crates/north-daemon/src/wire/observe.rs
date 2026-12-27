//! Deterministic projection. A cursor can stop between two wire observations
//! derived from one immutable host record, without consuming the record twice.
//!
//! Exposure policy (explicit, applied here and nowhere else): the remote
//! observer receives message content, not provider internals. Usage is
//! published on RAEP's dedicated usage event. Continuity fragments,
//! response metadata (provider request/response/conversation ids),
//! logprobs and safety ratings are withheld — they are host-internal
//! replay and diagnostics material, and a record carrying only withheld
//! material advances the private cursor without producing a frame.
//! Reasoning is forwarded only at `Full`/`Summary` visibility; at
//! `Redacted`/`Omitted` visibility both its start and its deltas are
//! withheld. Whole parts are forwarded with embedded continuity tokens
//! stripped, recursively. Everything else — text, refusal, tool-call,
//! media, provider-tool, citation and finish events — is forwarded
//! verbatim, so authorized observation never needs to guess which
//! native events existed.

mod position;

use super::{
    OperationGate,
    host::{execution_id, failure},
};
use north_domain::NorthDomain;
use north_runtime::{Cursor, Owner, Store, supervisor::ObservationReader};
use position::{Position, Progress, lifecycle};
use raep_ports::{ExecutionObservationPort, ObservationCursor, RuntimeError, RuntimeFuture};
use raep_types::{Event, ExecutionId, ExecutionLifecycle};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) struct Observations<S: Store> {
    owner: Owner,
    reader: ObservationReader<S>,
    gate: Arc<OperationGate>,
}

impl<S: Store> Observations<S> {
    pub(crate) fn new(
        owner: Owner,
        reader: ObservationReader<S>,
        gate: Arc<OperationGate>,
    ) -> Self {
        Self {
            owner,
            reader,
            gate,
        }
    }
}

impl<S: Store + Send + Sync + 'static> ExecutionObservationPort<NorthDomain> for Observations<S> {
    fn next<'a>(
        &'a self,
        id: &'a ExecutionId,
        after: Option<&'a ObservationCursor>,
    ) -> RuntimeFuture<'a, Option<(ObservationCursor, Event<NorthDomain>)>> {
        Box::pin(async move {
            let _operation = self.gate.enter()?;
            let Some(token) = after else {
                let start = Position {
                    cursor: Cursor::new(0),
                    progress: Progress::BeforeMessage,
                    reasoning: BTreeMap::new(),
                };
                let admitted = start.token(Cursor::new(0))?;
                return Ok(Some((
                    admitted,
                    lifecycle(id, ExecutionLifecycle::Admitted),
                )));
            };
            let mut position = Position::decode(token)?;
            if position.progress == Progress::Settled {
                return Ok(None);
            }
            let execution = execution_id(id)?;
            // Withheld native events advance only the private host
            // cursor (and the in-memory reasoning-visibility state);
            // every other record produces exactly one wire observation.
            for _ in 0..=16_384 {
                let Some((next, item)) = self
                    .reader
                    .next(&self.owner, &execution, position.cursor)
                    .await
                    .map_err(|error| failure(&error))?
                else {
                    return Ok(None);
                };
                if let Some(event) = position.project(id, next, item)? {
                    return Ok(Some(event));
                }
                position.cursor = next;
                tokio::task::coop::consume_budget().await;
            }
            Err(RuntimeError::OutcomeUnknown {
                message: "observation projection exhausted".into(),
            })
        })
    }

    fn acknowledge<'a>(
        &'a self,
        id: &'a ExecutionId,
        _cursor: &'a ObservationCursor,
        terminal: bool,
    ) -> RuntimeFuture<'a, ()> {
        Box::pin(async move {
            if !terminal {
                return Ok(());
            }
            let _operation = self.gate.enter()?;
            self.reader
                .acknowledge_observations(&self.owner, &execution_id(id)?)
                .await
                .map_err(|error| failure(&error))
        })
    }
}

#[cfg(test)]
#[path = "../../tests/private/observe/mod.rs"]
mod tests;
