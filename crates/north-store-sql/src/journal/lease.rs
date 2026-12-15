//! The physical database epoch never substitutes for protocol ownership.
//! Only allocations and retirement touch the shared capacity row.
use super::{
    Error, Journal, OwnershipLease, Result, Session, invalid, now,
    records::{self, Id},
    sql::{bytes, load, one, query, save},
    unavailable,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction as Tx};

impl Journal {
    pub(super) async fn claim(
        &self,
        resource: &str,
        owner: &str,
        ttl: i64,
    ) -> Result<OwnershipLease> {
        let id = self.namespace.resource_id(resource)?;
        let tx = crate::mutation(&self.db, self.epoch.as_ref())
            .await
            .map_err(unavailable)?;
        if self.bound {
            let (owner, session) = self.namespace.host(resource)?;
            if crate::session::session_open(
                &tx,
                &owner,
                &session,
                crate::session::SessionCheck::Lock,
            )
            .await
            .map_err(unavailable)?
                != Some(true)
            {
                return Err(invalid("no open host session"));
            }
        }
        let (revision, records) = load(&tx, &id).await?;
        if self.bound && revision.is_none() {
            return Err(invalid("missing journal allocation"));
        }
        let mut state = if revision.is_some() {
            records::decode(&self.namespace, resource, &records)?
        } else {
            Session::new(&self.namespace, resource)
        };
        let at = now()?;
        let current = state
            .header
            .lease
            .as_ref()
            .filter(|held| held.expires_at_millis > at);
        let current_deadline = current.map(|held| held.expires_at_millis);
        let token = if let Some(held) = current {
            if held.owner != owner {
                return Err(Error::LeaseHeld);
            }
            state.check(held.fencing_token)?;
            held.fencing_token
        } else {
            allocate(&tx, revision.is_none()).await?
        };
        let lease = OwnershipLease {
            resource: resource.into(),
            owner: owner.into(),
            fencing_token: token,
            expires_at_millis: at
                .checked_add(ttl)
                .ok_or_else(|| invalid("lease deadline overflow"))?,
        };
        state.header.fence = token;
        state.header.lease = Some(lease.clone());
        let after = records::encode_session(state)?;
        save(&tx, &id, revision, &records, &after).await?;
        let end = now()?;
        if lease.expires_at_millis <= end || current_deadline.is_some_and(|expiry| expiry <= end) {
            return Err(Error::StaleOwner {
                fencing_token: token,
            });
        }
        tx.commit().await.map_err(unavailable)?;
        Ok(lease)
    }

    pub(super) async fn surrender(&self, lease: &OwnershipLease) -> Result<()> {
        let id = self.namespace.resource_id(&lease.resource)?;
        let tx = crate::mutation(&self.db, self.epoch.as_ref())
            .await
            .map_err(unavailable)?;
        let (revision, records) = load(&tx, &id).await?;
        let Some(rev) = revision else {
            return Ok(());
        };
        let mut state = records::decode(&self.namespace, &lease.resource, &records)?;
        if !state.header.lease.as_ref().is_some_and(|held| {
            held.fencing_token == lease.fencing_token && held.owner == lease.owner
        }) {
            return Ok(());
        }
        state.header.lease = None;
        if state.header.retired {
            retire(&tx, &id, rev, false).await?;
        } else {
            let next = records::encode_session(state)?;
            save(&tx, &id, Some(rev), &records, &next).await?;
        }
        tx.commit().await.map_err(unavailable)
    }
}

pub(super) async fn allocate(tx: &Tx, new: bool) -> Result<u64> {
    let sql = if new {
        "UPDATE raep_capacity SET generation=generation+1,occupied=occupied+1 WHERE singleton=1 AND occupied<64 AND occupied-retained<32 AND generation<9223372036854775807"
    } else {
        "UPDATE raep_capacity SET generation=generation+1 WHERE singleton=1 AND generation<9223372036854775807"
    };
    let changed = tx
        .execute_raw(query(tx, sql, [])?)
        .await
        .map_err(unavailable)?;
    if changed.rows_affected() != 1 {
        return Err(Error::Capacity { max: 32 });
    }
    let row = tx
        .query_one_raw(query(
            tx,
            "SELECT generation FROM raep_capacity WHERE singleton=1",
            [],
        )?)
        .await
        .map_err(unavailable)?
        .ok_or_else(|| invalid("missing protocol capacity"))?;
    let generation: i64 = row.try_get("", "generation").map_err(unavailable)?;
    u64::try_from(generation).map_err(unavailable)
}

pub(super) async fn retire(tx: &Tx, id: &Id, revision: i64, retained: bool) -> Result<()> {
    tx.execute_raw(query(
        tx,
        "DELETE FROM raep_keys WHERE resource=?",
        [bytes(id)],
    )?)
    .await
    .map_err(unavailable)?;
    tx.execute_raw(query(
        tx,
        "DELETE FROM raep_segments WHERE resource=?",
        [bytes(id)],
    )?)
    .await
    .map_err(unavailable)?;
    one(
        tx,
        "DELETE FROM raep_sessions WHERE resource=? AND revision=?",
        [bytes(id), revision.into()],
    )
    .await?;
    let counter = if retained {
        "UPDATE raep_capacity SET occupied=occupied-1,retained=retained-1 WHERE singleton=1 AND retained>0"
    } else {
        "UPDATE raep_capacity SET occupied=occupied-1 WHERE singleton=1 AND occupied>retained"
    };
    one(tx, counter, []).await
}
