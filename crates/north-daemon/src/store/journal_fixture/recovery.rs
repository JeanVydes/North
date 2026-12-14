//! Read one typed recovery snapshot and reclassify unfinished operations
//! atomically. No host execution or durable capability is activated here.

use super::{
    Backing, Journal, ResultOf, bridge, events, interactions, invalid, receipts, session, sql,
};
use raep_ports::{DurableStorageError, JournalEntry, JournalRecovery, PendingExecution};
use std::collections::{BTreeMap, BTreeSet};

impl Journal {
    /// This disposable composition holds no domain authority. Recovery
    /// never grants permission to execute a prepared submission.
    pub(in crate::store) fn recover_fixture(
        &self,
        resource: &str,
        max_entries: usize,
        max_bytes: usize,
        max_operations: usize,
        token: u64,
    ) -> ResultOf<JournalRecovery> {
        if max_entries == 0 || max_bytes == 0 || max_operations == 0 {
            return Err(DurableStorageError::RecoveryLimit { max: 0 });
        }
        let id = session(resource)?;
        self.fenced(&id, token, |tx| {
            let key = self.key(&id);
            receipts::check_bound(tx, key, max_operations)?;
            interactions::check_bound(tx, key, max_operations)?;
            let pending_submissions = receipts::prepared(tx, key, max_operations)?;
            let pending_executions = events::pending::list(tx, key, max_operations)?;
            self.stream_in(tx, &id)?;
            let limits = events::Retention {
                count: max_entries,
                bytes: max_bytes,
            };
            let tail = events::tail(tx, key, limits)?;
            check_visible_checkpoints(&tail.entries, &pending_executions)?;
            if matches!(self.backing, Backing::Shared { .. }) {
                bridge::seal(tx, &self.namespace, &id)?;
            }
            // No state transition may survive a malformed or oversized snapshot.
            tx.execute(
                "UPDATE operations SET state='indeterminate'
                 WHERE principal=? AND scope=? AND session=? AND state='in_flight'",
                key,
            )
            .map_err(|error| sql(&error))?;
            Ok(JournalRecovery {
                stream: tail.stream,
                high_water: tail.high_water,
                entries: tail.entries,
                pending_executions,
                pending_submissions,
            })
        })
    }
}

// A checkpoint cannot contradict the latest retained observation included
// in this suffix. This does not infer missing history outside the suffix
// or detect rollback of the entire durable database.
fn check_visible_checkpoints(
    entries: &[JournalEntry],
    pending: &[PendingExecution],
) -> ResultOf<()> {
    let by_execution: BTreeMap<_, _> = pending
        .iter()
        .map(|item| (&item.execution_id, item))
        .collect();
    let mut seen = BTreeSet::new();
    for entry in entries.iter().rev() {
        let event = &entry.envelope.message;
        let Some(id) = event.execution() else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        let current = by_execution.get(id);
        if event.is_terminal() {
            if current.is_some() {
                return Err(invalid("terminal execution still pending"));
            }
        } else if current.is_none_or(|checkpoint| {
            checkpoint.cursor != entry.cursor
                || entry
                    .operation
                    .as_ref()
                    .is_some_and(|key| key != &checkpoint.key)
        }) {
            return Err(invalid("lost or inconsistent execution checkpoint"));
        }
    }
    Ok(())
}
