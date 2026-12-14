//! Disposable SQLite backing for the pinned RAEP storage conformance suite.
//! Only standalone conformance accepts synthetic session IDs without host
//! rows. No production migration, ownership grant or recovery capability.
//! Callers never receive a live transaction or hold one across a future.

use super::{SqliteStore, bridge};
use north_runtime::Owner;
use raep_ports::DurableStorageError;
use raep_types::{SessionId, StreamId};
use rusqlite::{Connection, TransactionBehavior, params};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

mod bound;
mod codec;
mod events;
mod interactions;
mod lease;
mod port;
mod receipts;
pub(super) use receipts::check_active_submission;
mod recovery;
pub(super) mod schema;
mod tests;

type ResultOf<T> = Result<T, DurableStorageError>;

/// Controlled Unix milliseconds. All handles share the durable manual clock.
/// Advancing it is a separate test action, not inferred from a caller's
/// timestamp or rolled back on a rejected operation. Not a wall-clock source.
#[derive(Clone, Copy)]
pub(super) struct WallMillis(i64);

pub(super) struct Journal {
    namespace: Owner,
    backing: Backing,
}

/// Standalone conformance accepts synthetic resources. Only the explicitly
/// combined fixture shares a connection, transaction and lifetime lease
/// with the host; it never opens the database a second time.
enum Backing {
    Standalone(Box<Mutex<Connection>>),
    Shared {
        store: Arc<SqliteStore>,
        binding: [u8; 32],
    },
}

fn sql(error: &rusqlite::Error) -> DurableStorageError {
    // The port only carries strings. Never include SQL, parameters or paths.
    let code = error.sqlite_error_code();
    DurableStorageError::Backend(format!("journal database failure: {code:?}"))
}

fn invalid(reason: &'static str) -> DurableStorageError {
    DurableStorageError::Integrity(reason.to_owned())
}

fn session(resource: &str) -> ResultOf<SessionId> {
    if resource.len() > 512 {
        return Err(invalid("session exceeds identifier bound"));
    }
    SessionId::new(resource).map_err(|_| invalid("invalid session identifier"))
}

impl Journal {
    fn open(path: &Path, namespace: Owner) -> ResultOf<Self> {
        Ok(Self {
            namespace,
            backing: Backing::Standalone(Box::new(Mutex::new(schema::open(path)?))),
        })
    }

    pub(super) fn shared(store: Arc<SqliteStore>, namespace: Owner, binding: [u8; 32]) -> Self {
        Self {
            namespace,
            backing: Backing::Shared { store, binding },
        }
    }

    fn key<'a>(&'a self, id: &'a SessionId) -> [&'a str; 3] {
        [
            self.namespace.principal().as_str(),
            self.namespace.scope().as_str(),
            id.as_str(),
        ]
    }

    fn write<T>(&self, action: impl FnOnce(&Connection, WallMillis) -> ResultOf<T>) -> ResultOf<T> {
        let connection = match &self.backing {
            Backing::Standalone(db) => db.as_ref(),
            Backing::Shared { store, .. } => &store.connection,
        };
        let mut db = connection
            .lock()
            .map_err(|_| DurableStorageError::Backend("journal lock poisoned".into()))?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| sql(&error))?;
        let result = action(&tx, schema::checked_clock(&tx)?)?;
        tx.commit().map_err(|error| sql(&error))?;
        Ok(result)
    }

    fn advance_to(&self, instant: WallMillis) -> ResultOf<()> {
        self.write(|tx, now| {
            if instant.0 < now.0 {
                return Err(invalid("clock moved backwards"));
            }
            tx.execute("UPDATE clock SET millis=? WHERE slot=1", [instant.0])
                .map_err(|error| sql(&error))?;
            Ok(())
        })
    }

    /// Minimal resource identity, deliberately not a recovery snapshot.
    fn stream(&self, resource: &str, token: u64) -> ResultOf<StreamId> {
        let id = session(resource)?;
        self.fenced(&id, token, |tx| self.stream_in(tx, &id))
    }

    fn stream_in(&self, tx: &Connection, id: &SessionId) -> ResultOf<StreamId> {
        let key = self.key(id);
        let existing: Option<String> = tx
            .query_row(
                "SELECT stream FROM resources WHERE principal=? AND scope=? AND session=?",
                key,
                |row| row.get(0),
            )
            .map_err(|error| sql(&error))?;
        if let Some(stored) = existing {
            return StreamId::new(stored).map_err(|_| invalid("invalid stored stream"));
        }
        if matches!(self.backing, Backing::Shared { .. }) {
            return Err(invalid("missing registered stream"));
        }
        let stream = StreamId::generate();
        let [principal, scope, session] = key;
        tx.execute(
            "UPDATE resources SET stream=? WHERE principal=? AND scope=? AND session=?",
            params![stream.as_str(), principal, scope, session],
        )
        .map_err(|error| sql(&error))?;
        Ok(stream)
    }

    /// Retirement clears only the resource state modeled here. The port
    /// permits a new stream under the same still-live fence. This is not Close.
    fn remove(&self, resource: &str, token: u64) -> ResultOf<()> {
        let id = session(resource)?;
        self.fenced(&id, token, |tx| {
            let key = self.key(&id);
            if matches!(self.backing, Backing::Shared { .. }) {
                return Err(invalid("host-bound retirement is not supported"));
            }
            for statement in [
                "DELETE FROM journal_events WHERE principal=? AND scope=? AND session=?",
                "DELETE FROM pending_executions WHERE principal=? AND scope=? AND session=?",
                "DELETE FROM interaction_ledgers WHERE principal=? AND scope=? AND session=?",
                "DELETE FROM operations WHERE principal=? AND scope=? AND session=?",
                "UPDATE resources SET stream=NULL,high_water=X'0000000000000000'
                 WHERE principal=? AND scope=? AND session=?",
            ] {
                tx.execute(statement, key).map_err(|error| sql(&error))?;
            }
            Ok(())
        })
    }
}
