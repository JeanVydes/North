//! Active run guard and worker failure tracking for [`super::dispatcher`].

use std::sync::Arc;
use tokio::task::JoinError;

use crate::ExecutionId;

use super::{Shared, Supervised, SupervisionError};

pub(super) struct ActiveRun<S> {
    pub(super) owner: Arc<Shared<S>>,
    pub(super) id: ExecutionId,
    pub(super) run: Arc<super::Active>,
}

impl<S> Drop for ActiveRun<S> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.owner.active.lock()
            && active
                .get(&self.id)
                .is_some_and(|run| Arc::ptr_eq(run, &self.run))
        {
            active.remove(&self.id);
        }
        self.run.changed.notify_waiters();
    }
}

pub(super) fn record_failure<E>(
    first: &mut Option<SupervisionError<E>>,
    done: Result<Supervised<(), E>, JoinError>,
) {
    let result = done
        .map_err(SupervisionError::from)
        .and_then(std::convert::identity);
    if let Err(error) = result
        && first.as_ref().is_none_or(|prior| {
            prior.is_settled_inference_failure() && !error.is_settled_inference_failure()
        })
    {
        *first = Some(error);
    }
}
