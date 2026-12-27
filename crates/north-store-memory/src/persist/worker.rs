//! Dedicated OS worker thread isolating blocking [`super::PersistentMemory`] I/O.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        mpsc::{self, SyncSender, TrySendError},
    },
    task::{Context, Poll, Waker},
    thread::{self, JoinHandle},
};

use north_runtime::{StoreError, Stored};

use super::{PersistenceError, PersistentState};

const QUEUE_CAPACITY: usize = 64;

type Job = Box<dyn FnOnce(&mut PersistentState) + Send + 'static>;
type Task<T> =
    Box<dyn FnOnce(&mut PersistentState) -> Stored<T, PersistenceError> + Send + 'static>;

pub(super) struct Worker {
    tx: Mutex<Option<SyncSender<Job>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Worker {
    pub(super) fn spawn(mut state: PersistentState) -> Result<Arc<Self>, PersistenceError> {
        let (tx, rx) = mpsc::sync_channel::<Job>(QUEUE_CAPACITY);
        let handle = thread::Builder::new()
            .name("north-memory-io".to_owned())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    job(&mut state);
                }
            })
            .map_err(PersistenceError::Io)?;
        Ok(Arc::new(Self {
            tx: Mutex::new(Some(tx)),
            thread: Mutex::new(Some(handle)),
        }))
    }

    pub(super) fn shutdown(&self) {
        if let Ok(mut tx) = self.tx.lock() {
            tx.take();
        }
        if let Ok(mut thread) = self.thread.lock()
            && let Some(handle) = thread.take()
        {
            let _ = handle.join();
        }
    }

    fn send(&self, job: Job) -> Stored<(), PersistenceError> {
        let guard = self.tx.lock().map_err(|_| StoreError::Corrupt)?;
        let Some(sender) = guard.as_ref() else {
            return Err(StoreError::Backend(PersistenceError::WorkerStopped));
        };
        match sender.try_send(job) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(StoreError::Limit),
            Err(TrySendError::Disconnected(_)) => {
                Err(StoreError::Backend(PersistenceError::WorkerStopped))
            }
        }
    }
}

struct Slot<T> {
    value: Option<Stored<T, PersistenceError>>,
    waker: Option<Waker>,
}

pub(super) struct DispatchFuture<T> {
    worker: Arc<Worker>,
    task: Option<Task<T>>,
    slot: Arc<Mutex<Slot<T>>>,
}

impl<T: Send + 'static> DispatchFuture<T> {
    pub(super) fn new(
        worker: Arc<Worker>,
        task: impl FnOnce(&mut PersistentState) -> Stored<T, PersistenceError> + Send + 'static,
    ) -> Self {
        Self {
            worker,
            task: Some(Box::new(task)),
            slot: Arc::new(Mutex::new(Slot {
                value: None,
                waker: None,
            })),
        }
    }
}

impl<T: Send + 'static> Unpin for DispatchFuture<T> {}

impl<T: Send + 'static> Future for DispatchFuture<T> {
    type Output = Stored<T, PersistenceError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if let Some(task) = this.task.take() {
            let slot = Arc::clone(&this.slot);
            if let Ok(mut guard) = slot.lock() {
                guard.waker = Some(cx.waker().clone());
            }
            let job: Job = Box::new(move |state| {
                let result = task(state);
                if let Ok(mut guard) = slot.lock() {
                    guard.value = Some(result);
                    if let Some(waker) = guard.waker.take() {
                        waker.wake();
                    }
                }
            });
            if let Err(error) = this.worker.send(job) {
                return Poll::Ready(Err(error));
            }
        }
        let Ok(mut guard) = this.slot.lock() else {
            return Poll::Ready(Err(StoreError::Corrupt));
        };
        if let Some(value) = guard.value.take() {
            Poll::Ready(value)
        } else {
            guard.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}
