//! Fault injection controls for the in-memory conversation fixture.

use north_conversations::{BackendFailure, StorageOperation, StoreError};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
pub(crate) struct FaultControl {
    pub(super) release_calls: AtomicUsize,
    pub(super) release_failures: AtomicUsize,
    pub(super) get_failures: AtomicUsize,
    pub(super) get_missing: AtomicUsize,
}

impl FaultControl {
    pub(crate) fn fail_release(&self, count: usize) {
        self.release_failures.store(count, Ordering::SeqCst);
    }

    pub(crate) fn fail_get(&self, count: usize) {
        self.get_failures.store(count, Ordering::SeqCst);
    }

    pub(crate) fn hide_get(&self, count: usize) {
        self.get_missing.store(count, Ordering::SeqCst);
    }

    pub(crate) fn release_calls(&self) -> usize {
        self.release_calls.load(Ordering::SeqCst)
    }
}

pub(super) fn consume(counter: &AtomicUsize) -> bool {
    let mut current = counter.load(Ordering::SeqCst);
    loop {
        let Some(next) = current.checked_sub(1) else {
            return false;
        };
        match counter.compare_exchange(current, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
}

pub(super) fn backend_failure(operation: StorageOperation) -> StoreError {
    StoreError::Backend(BackendFailure {
        operation,
        source: Box::new(std::io::Error::other("injected backend failure")),
    })
}
