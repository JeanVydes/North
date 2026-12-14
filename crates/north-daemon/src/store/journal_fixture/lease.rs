//! Fences are database-wide, not per namespace: the pinned journal port
//! presents just (session, token) on writes, without a separate holder ID.

use super::{Backing, Journal, ResultOf, WallMillis, bridge, invalid, session, sql};
use raep_ports::{DurableStorageError, OwnershipLease};
use raep_types::SessionId;
use rusqlite::{Connection, OptionalExtension, params};

pub(super) const MAX_RESOURCES: usize = 128;

fn stale(fencing_token: u64) -> DurableStorageError {
    DurableStorageError::StaleOwner { fencing_token }
}

fn allocate(tx: &Connection) -> ResultOf<u64> {
    let last: i64 = tx
        .query_row("SELECT last_token FROM clock WHERE slot=1", [], |r| {
            r.get(0)
        })
        .map_err(|error| sql(&error))?;
    let next = last
        .checked_add(1)
        .ok_or_else(|| invalid("journal fence exhausted"))?;
    tx.execute("UPDATE clock SET last_token=? WHERE slot=1", [next])
        .map_err(|error| sql(&error))?;
    u64::try_from(next).map_err(|_| invalid("invalid journal fence"))
}

fn check_capacity(
    tx: &Connection,
    now: WallMillis,
    namespace: &north_runtime::Owner,
) -> ResultOf<()> {
    // Released/expired resources without stream state can leave the bounded
    // test directory. They do not own the token floor.
    tx.execute(
        "DELETE FROM resources WHERE principal=? AND scope=? AND stream IS NULL
         AND (holder IS NULL OR deadline<=?)
         AND NOT EXISTS(SELECT 1 FROM operations o WHERE o.principal=resources.principal
                         AND o.scope=resources.scope AND o.session=resources.session)
         AND NOT EXISTS(SELECT 1 FROM interaction_ledgers i WHERE i.principal=resources.principal
                         AND i.scope=resources.scope AND i.session=resources.session)
         AND NOT EXISTS(SELECT 1 FROM pending_executions p WHERE p.principal=resources.principal
                         AND p.scope=resources.scope AND p.session=resources.session)",
        params![
            namespace.principal().as_str(),
            namespace.scope().as_str(),
            now.0
        ],
    )
    .map_err(|error| sql(&error))?;
    let count: i64 = tx
        .query_row("SELECT count(*) FROM resources", [], |r| r.get(0))
        .map_err(|error| sql(&error))?;
    if usize::try_from(count).map_err(|_| invalid("invalid resource count"))? >= MAX_RESOURCES {
        return Err(DurableStorageError::Capacity { max: MAX_RESOURCES });
    }
    Ok(())
}

impl Journal {
    fn current(
        &self,
        tx: &Connection,
        id: &SessionId,
        now: WallMillis,
    ) -> ResultOf<Option<OwnershipLease>> {
        let [p, s, r] = self.key(id);
        tx.query_row(
            "SELECT holder,token,deadline FROM resources
             WHERE principal=? AND scope=? AND session=? AND deadline>?",
            params![p, s, r, now.0],
            |row| {
                Ok(OwnershipLease {
                    resource: r.to_owned(),
                    owner: row.get(0)?,
                    fencing_token: {
                        let token: i64 = row.get(1)?;
                        u64::try_from(token)
                            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, token))?
                    },
                    expires_at_millis: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(|error| sql(&error))
    }

    fn claim(
        &self,
        tx: &Connection,
        id: &SessionId,
        holder: &str,
        now: WallMillis,
    ) -> ResultOf<u64> {
        if let Some(current) = self.current(tx, id, now)? {
            if current.owner != holder {
                return Err(DurableStorageError::LeaseHeld);
            }
            return Ok(current.fencing_token);
        }
        let existing: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM resources WHERE principal=? AND scope=? AND session=?)",
            self.key(id), |r| r.get(0)).map_err(|error| sql(&error))?;
        if !existing {
            check_capacity(tx, now, &self.namespace)?;
        }
        allocate(tx)
    }

    pub(in crate::store) fn acquire(
        &self,
        resource: &str,
        owner: &str,
        ttl_millis: i64,
    ) -> ResultOf<OwnershipLease> {
        let id = session(resource)?;
        if owner.is_empty() || owner.len() > 512 || ttl_millis <= 0 {
            return Err(invalid("invalid lease parameters"));
        }
        self.write(|tx, now| {
            let stream = match &self.backing {
                Backing::Standalone(_) => None,
                Backing::Shared { .. } => Some(bridge::claim(tx, &self.namespace, &id)?),
            };
            let expires_at_millis = now
                .0
                .checked_add(ttl_millis)
                .ok_or_else(|| invalid("lease deadline overflow"))?;
            let fencing_token = self.claim(tx, &id, owner, now)?;
            let [p, s, r] = self.key(&id);
            let stored =
                i64::try_from(fencing_token).map_err(|_| invalid("invalid journal fence"))?;
            let changed = tx
                .execute(
                    "INSERT INTO resources(principal,scope,session,holder,token,deadline,stream)
                 VALUES(?,?,?,?,?,?,?) ON CONFLICT(principal,scope,session) DO UPDATE SET
                 holder=excluded.holder,token=excluded.token,deadline=excluded.deadline
                 WHERE excluded.stream IS NULL OR resources.stream=excluded.stream",
                    params![
                        p,
                        s,
                        r,
                        owner,
                        stored,
                        expires_at_millis,
                        stream.as_ref().map(raep_types::StreamId::as_str)
                    ],
                )
                .map_err(|error| sql(&error))?;
            if changed != 1 {
                return Err(invalid("registered stream differs from journal"));
            }
            Ok(OwnershipLease {
                resource: id.as_str().to_owned(),
                owner: owner.to_owned(),
                fencing_token,
                expires_at_millis,
            })
        })
    }

    pub(super) fn release(&self, lease: &OwnershipLease) -> ResultOf<()> {
        let id = session(&lease.resource)?;
        if lease.owner.is_empty() || lease.owner.len() > 512 {
            return Err(invalid("invalid lease holder"));
        }
        self.fenced(&id, lease.fencing_token, |tx| {
            let [p, s, r] = self.key(&id);
            let changed = tx
                .execute(
                    "UPDATE resources SET holder=NULL,deadline=NULL
                 WHERE principal=? AND scope=? AND session=? AND holder=?",
                    params![p, s, r, lease.owner],
                )
                .map_err(|error| sql(&error))?;
            if changed != 1 {
                return Err(stale(lease.fencing_token));
            }
            Ok(())
        })
    }

    /// Only synchronous bounded SQLite work inside this immediate transaction.
    /// Check under the write reservation, not via a preceding separate read.
    pub(super) fn fenced<T>(
        &self,
        id: &SessionId,
        token: u64,
        action: impl FnOnce(&Connection) -> ResultOf<T>,
    ) -> ResultOf<T> {
        self.write(|tx, now| {
            let current = self.current(tx, id, now)?.ok_or_else(|| stale(token))?;
            if current.fencing_token != token {
                return Err(stale(token));
            }
            if matches!(self.backing, Backing::Shared { .. })
                && self.stream_in(tx, id)? != bridge::stream(tx, &self.namespace, id)?
            {
                return Err(invalid("registered stream differs from journal"));
            }
            action(tx)
        })
    }
}
