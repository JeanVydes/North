//! Observation does not own execution, and missing task ownership is explicit.

use crate::{Cursor, ExecutionId, Observation, Owner, State, Store};

use super::{Supervised, SupervisionError, Supervisor};

impl<S: Store + Send + Sync + 'static> Supervisor<S> {
    /// Fetch the next committed observation, waiting for progress when owned.
    /// Each observer maintains its own cursor; reads do not acknowledge events.
    /// Returns `None` only after the terminal state has no event after the cursor.
    ///
    /// # Errors
    /// Reports scope or persistence errors, invalid cursors, or unknown state
    /// when nonterminal work has no worker and no observation left to deliver.
    pub async fn next(
        &self,
        owner: &Owner,
        id: &ExecutionId,
        cursor: Cursor,
    ) -> Supervised<Option<(Cursor, Observation)>, S::Error> {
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
