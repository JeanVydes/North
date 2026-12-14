//! Definitive receipt and optional event commit. All mutations use the same
//! fenced transaction; no host or provider can be called from this path.
pub(super) mod kind;
mod tests;

use super::super::{
    Backing, bridge,
    events::{self, Retention, pending},
    interactions,
};
use super::{Journal, Response, ResultOf, codec, inputs, invalid, sql};
use kind::Kind;
use raep_core::{Fingerprint, OperationKey};
use raep_ports::{JournalEntry, PendingExecution};
use raep_types::{InvocationOutcome, SessionId};
use rusqlite::{Connection, params, types::ValueRef};

impl Journal {
    pub(in crate::store) fn settle_operation(
        &self,
        session: &SessionId,
        key: &OperationKey,
        fingerprint: &Fingerprint,
        outcome: &Response,
        at: i64,
        token: u64,
    ) -> ResultOf<()> {
        self.fenced(session, token, |tx| {
            Reservation::load_and_seal(tx, self, session, key, fingerprint, Some(outcome))?
                .commit(tx, outcome, at, None)
        })
    }

    pub(in super::super) fn append_and_settle_operation(
        &self,
        entry: &JournalEntry,
        key: &OperationKey,
        fingerprint: &Fingerprint,
        outcome: &Response,
        at: i64,
        token: u64,
    ) -> ResultOf<()> {
        self.fenced(entry.session(), token, |tx| {
            entry.validate_operation(key)?;
            Reservation::load_and_seal(tx, self, entry.session(), key, fingerprint, Some(outcome))?
                .commit(tx, outcome, at, Some(entry))
        })
    }

    pub(in super::super) fn mark_operation_indeterminate(
        &self,
        session: &SessionId,
        key: &OperationKey,
        fingerprint: &Fingerprint,
        token: u64,
    ) -> ResultOf<()> {
        self.fenced(session, token, |tx| {
            let record = Reservation::load_and_seal(tx, self, session, key, fingerprint, None)?;
            let [p, s, r] = record.owner;
            let changed = tx
                .execute(
                    "UPDATE operations SET state='indeterminate'
                 WHERE principal=? AND scope=? AND session=?
                 AND op_key=? AND fingerprint=? AND state!='terminal'",
                    params![p, s, r, record.bytes, fingerprint.as_bytes().as_slice()],
                )
                .map_err(|e| sql(&e))?;
            if changed != 1 {
                return Err(invalid("missing unresolved reservation"));
            }
            Ok(())
        })
    }
}

/// Only constructed by loading an exact unresolved reservation under the fence.
struct Reservation<'a> {
    owner: [&'a str; 3],
    session: &'a SessionId,
    key: &'a OperationKey,
    fingerprint: &'a Fingerprint,
    bytes: Vec<u8>,
    kind: Kind,
}

impl<'a> Reservation<'a> {
    /// Both definitive and uncertain transitions retire unused authority.
    /// A rejected submission cannot become fresh again after receipt expiry.
    /// Any later validation failure rolls this back with the entire mutation.
    fn load_and_seal(
        tx: &Connection,
        db: &'a Journal,
        session: &'a SessionId,
        key: &'a OperationKey,
        fingerprint: &'a Fingerprint,
        outcome: Option<&Response>,
    ) -> ResultOf<Self> {
        let owner @ [p, s, r] = db.key(session);
        let bytes = codec::encode_record(key)?;
        let mut query = tx
            .prepare(
                "SELECT o.kind,o.intent_ref,i.input FROM operations o
             LEFT JOIN prepared_submissions i USING(principal,scope,op_key)
             WHERE o.principal=? AND o.scope=? AND o.session=? AND o.op_key=?
             AND o.fingerprint=? AND o.state!='terminal'",
            )
            .map_err(|e| sql(&e))?;
        let mut rows = query
            .query(params![p, s, r, bytes, fingerprint.as_bytes().as_slice()])
            .map_err(|e| sql(&e))?;
        let row = rows
            .next()
            .map_err(|e| sql(&e))?
            .ok_or_else(|| invalid("missing, settled or mismatched reservation"))?;
        let field = |n: usize| row.get_ref(n).map_err(|e| sql(&e));
        let kind = Kind::read(field(0)?, field(1)?)?;
        if matches!(kind, Kind::Submission) {
            inputs::checked(field(2)?, session, key, fingerprint)?;
            if matches!(db.backing, Backing::Shared { .. }) {
                if let Some(response) = outcome {
                    bridge::check_settlement(
                        tx,
                        &db.namespace,
                        session,
                        key,
                        fingerprint,
                        response,
                    )?;
                }
                bridge::seal_one(tx, &db.namespace, session, key)?;
            }
        } else if field(2)? != ValueRef::Null {
            return Err(invalid("unexpected prepared input"));
        }
        Ok(Self {
            owner,
            session,
            key,
            fingerprint,
            bytes,
            kind,
        })
    }

    fn commit(
        &self,
        tx: &Connection,
        outcome: &Response,
        at: i64,
        entry: Option<&JournalEntry>,
    ) -> ResultOf<()> {
        self.kind.validate(outcome, self.session)?;
        let encoded = codec::encode_record(outcome)?;
        let execution = match outcome {
            Response::Accepted(receipt) => Some(&receipt.execution),
            Response::Invoked(InvocationOutcome::Started(id)) => Some(id),
            _ => None,
        };
        if let Some(id) = execution {
            if let Some(event) = entry {
                event.validate_submission(self.key, outcome)?;
            }
            let value = PendingExecution {
                execution_id: id.clone(),
                key: self.key.clone(),
                contract: match &self.kind {
                    Kind::Invocation(contract) => Some(contract.clone()),
                    _ => None,
                },
                cursor: None,
                output_cursor: None,
                last_lifecycle: None,
            };
            pending::insert(tx, self.owner, &value)?;
        }
        if let Some(event) = entry {
            // This is the sole observation/ledger advance, including the first event.
            events::append(tx, self.owner, event, Retention::FULL)?;
        }
        if let Kind::Interaction(id) = &self.kind {
            interactions::settle(tx, self.owner, self.key, id, outcome)?;
        }
        self.finish(tx, &encoded, at)
    }

    fn finish(&self, tx: &Connection, encoded: &[u8], at: i64) -> ResultOf<()> {
        let [p, s, r] = self.owner;
        if matches!(self.kind, Kind::Submission) {
            let removed = tx
                .execute(
                    "DELETE FROM prepared_submissions WHERE principal=? AND scope=? AND op_key=?",
                    params![p, s, self.bytes],
                )
                .map_err(|e| sql(&e))?;
            if removed != 1 {
                return Err(invalid("missing prepared input"));
            }
        }
        let changed = tx
            .execute(
                "UPDATE operations SET state='terminal',outcome=?,recorded_at=?
             WHERE principal=? AND scope=? AND session=?
             AND op_key=? AND fingerprint=? AND state!='terminal'",
                params![
                    encoded,
                    at,
                    p,
                    s,
                    r,
                    self.bytes,
                    self.fingerprint.as_bytes().as_slice()
                ],
            )
            .map_err(|e| sql(&e))?;
        if changed != 1 {
            return Err(invalid("lost reservation"));
        }
        Ok(())
    }
}
