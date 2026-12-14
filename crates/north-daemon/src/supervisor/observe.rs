//! Observation does not own execution, and missing task ownership is explicit.

use north_runtime::{Cursor, ExecutionId, Observation, Owner, Snapshot, State, Store};

use super::{Supervised, SupervisionError, Supervisor};

impl Supervisor {
    /// Read only the current state of an execution belonging to an open session.
    /// The adapter must establish attachment membership before calling this path.
    pub(crate) async fn open_session_snapshot(
        &self,
        owner: &Owner,
        id: &ExecutionId,
    ) -> Supervised<Snapshot> {
        self.shared.authorize(owner)?;
        let (caller, target) = (owner.clone(), id.clone());
        self.shared
            .access(move |store| store.open_session_snapshot(&caller, &target))
            .await
    }

    pub(crate) async fn next(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        cursor: Cursor,
    ) -> Supervised<Option<(Cursor, Observation)>> {
        self.shared.authorize(owner)?;
        loop {
            let wake = self.shared.changed.notified();
            tokio::pin!(wake);
            wake.as_mut().enable();
            let (caller, target) = (owner.clone(), id.clone());
            let (next, state) = self
                .shared
                .access(move |store| {
                    let state = store.snapshot(&caller, &target)?;
                    let next = store.next(&caller, &target, cursor)?;
                    Ok((next, state.state()))
                })
                .await?;
            if next.is_some() || matches!(state, State::Terminal(_)) {
                return Ok(next);
            }
            if matches!(state, State::Admitted | State::Active | State::Cancelling)
                && self.shared.token(id)?.is_none()
            {
                let (owner, id) = (owner.clone(), id.clone());
                let (next, ended) = self
                    .shared
                    .access(move |store| {
                        let snapshot = store.snapshot(&owner, &id)?;
                        Ok((
                            store.next(&owner, &id, cursor)?,
                            matches!(snapshot.state(), State::Terminal(_)),
                        ))
                    })
                    .await?;
                if next.is_some() || ended {
                    return Ok(next);
                }
                return Err(SupervisionError::Unknown);
            }
            wake.await;
        }
    }
}
