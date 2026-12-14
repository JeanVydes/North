//! A deterministic post-commit pause for the integration fixture.
use std::sync::{Arc, Mutex, mpsc};

use north_runtime::StoreError;

use super::{ResultOf, lock};

pub(crate) struct ReceiptBarrier {
    pub(crate) waiting: tokio::sync::Notify,
    pub(crate) release: Mutex<mpsc::Receiver<()>>,
}

impl ReceiptBarrier {
    pub(super) async fn pause(self: &Arc<Self>) -> ResultOf<()> {
        let wait = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            wait.waiting.notify_one();
            lock(&wait.release)?
                .recv_timeout(std::time::Duration::from_secs(3))
                .map_err(|_| StoreError::Corrupt)
        })
        .await
        .map_err(|_| StoreError::Corrupt)?
    }
}
