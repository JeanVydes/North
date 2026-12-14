//! Tracks admitted wire operations that can access the composed store.
use std::sync::{Mutex, PoisonError};

use raep_ports::RuntimeError;
use tokio_util::task::{TaskTracker, task_tracker::TaskTrackerToken};

#[derive(Default)]
pub(crate) struct OperationGate {
    // Serialize storage-operation registration against shutdown.
    tracker: Mutex<TaskTracker>,
}

impl OperationGate {
    pub(super) fn accepting(&self) -> bool {
        self.tracker
            .lock()
            .is_ok_and(|tracker| !tracker.is_closed())
    }

    pub(super) fn enter(&self) -> Result<TaskTrackerToken, RuntimeError> {
        let tracker = self.tracker.lock().map_err(|_| RuntimeError::NotFound)?;
        if tracker.is_closed() {
            return Err(RuntimeError::NotFound);
        }
        Ok(tracker.token())
    }

    pub(crate) fn close(&self) -> TaskTracker {
        let tracker = self.tracker.lock().unwrap_or_else(PoisonError::into_inner);
        let _closed = tracker.close();
        tracker.clone()
    }
}

#[tokio::test]
async fn close_prevents_fresh_store_access_and_waits_for_existing_use()
-> Result<(), Box<dyn std::error::Error>> {
    let gate = OperationGate::default();
    let admitted = gate.enter()?;
    let tracker = gate.close();
    assert_eq!(tracker.len(), 1);
    assert!(!gate.accepting());
    assert!(matches!(gate.enter(), Err(RuntimeError::NotFound)));
    drop(admitted);
    tokio::time::timeout(std::time::Duration::from_secs(1), tracker.wait()).await?;
    Ok(())
}
