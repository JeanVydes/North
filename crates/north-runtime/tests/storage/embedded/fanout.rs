//! Verify execution-scoped notification fanout through public readers.
use super::{
    Arc, Check, Cursor, DEADLINE, ExecutionId, Memory, NonZeroUsize, Observation, Owner, State,
    Store, Supervisor, generation, owner, probe, request,
};
use north_runtime::supervisor::BoundModel;
use std::{
    future::Future,
    sync::atomic::{AtomicUsize, Ordering},
    task::{Context, Poll, Wake, Waker},
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Counts {
    snapshot: AtomicUsize,
    next: AtomicUsize,
}
impl Counts {
    fn take(&self) -> (usize, usize) {
        (
            self.snapshot.swap(0, Ordering::SeqCst),
            self.next.swap(0, Ordering::SeqCst),
        )
    }
}
pub(crate) struct Recorder {
    owner: Owner,
    a: (ExecutionId, Counts),
    b: (ExecutionId, Counts),
}
impl Recorder {
    pub(crate) fn record(&self, owner: &Owner, id: &ExecutionId, next: bool) {
        let side = if owner != &self.owner {
            return;
        } else if id == &self.a.0 {
            &self.a.1
        } else if id == &self.b.0 {
            &self.b.1
        } else {
            return;
        };
        if next { &side.next } else { &side.snapshot }.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct WakeCount {
    count: AtomicUsize,
    changed: Notify,
}
impl Wake for WakeCount {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.count.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_one();
    }
}

#[tokio::test]
async fn only_the_affected_reader_wakes_then_guard_loss_wakes_its_waiter() -> Check {
    let owner = owner("fanout")?;
    let a = request("a", "exact", "a")?;
    let b = request("b", "exact", "b")?;
    let reads = Arc::new(Recorder {
        owner: owner.clone(),
        a: (a.execution().clone(), Counts::default()),
        b: (b.execution().clone(), Counts::default()),
    });
    let db = Memory {
        reads: Some(Arc::clone(&reads)),
        ..Memory::default()
    };
    let tail = Arc::new(Notify::new());
    let mut ma = probe(&db, &owner, &reads.a.0)?;
    let mut mb = probe(&db, &owner, &reads.b.0)?;
    ma.tail = Some(Arc::clone(&tail));
    mb.tail = Some(Arc::clone(&tail));
    let (ca, cb) = (Arc::clone(&ma.control), Arc::clone(&mb.control));
    let stop = CancellationToken::new();
    let cap = NonZeroUsize::new(2).ok_or("invalid fixture capacity")?;
    let (runtime, mut worker) =
        Supervisor::start(db.clone(), &owner, cap, cap, stop.clone()).await?;
    let result = tokio::time::timeout(DEADLINE, async {
        runtime
            .submit(
                &owner,
                a,
                BoundModel::new(Arc::new(ma), [1; 32]),
                generation()?,
            )
            .await?;
        runtime
            .submit(
                &owner,
                b,
                BoundModel::new(Arc::new(mb), [1; 32]),
                generation()?,
            )
            .await?;
        ca.entered.notified().await;
        cb.entered.notified().await;
        let (sa, sb) = (
            db.snapshot(&owner, &reads.a.0).await?,
            db.snapshot(&owner, &reads.b.0).await?,
        );
        assert_eq!((sa.state(), sb.state()), (State::Active, State::Active));
        assert_eq!((sa.cursor(), sb.cursor()), (Cursor::new(1), Cursor::new(1)));
        let reader_a = runtime.observations();
        let reader_b = runtime.observations();
        let mut fa = std::pin::pin!(reader_a.next(&owner, &reads.a.0, sa.cursor()));
        let mut fb = std::pin::pin!(reader_b.next(&owner, &reads.b.0, sb.cursor()));
        let (wa, wb) = (
            Arc::new(WakeCount::default()),
            Arc::new(WakeCount::default()),
        );
        let (waker_a, waker_b) = (Waker::from(Arc::clone(&wa)), Waker::from(Arc::clone(&wb)));
        let _startup = (reads.a.1.take(), reads.b.1.take());
        assert!(
            fa.as_mut()
                .poll(&mut Context::from_waker(&waker_a))
                .is_pending()
        );
        assert!(
            fb.as_mut()
                .poll(&mut Context::from_waker(&waker_b))
                .is_pending()
        );
        assert_eq!(reads.a.1.take(), (1, 1));
        assert_eq!(reads.b.1.take(), (1, 1));
        ca.release.notify_one();
        wa.changed.notified().await;
        let Poll::Ready(a) = fa.as_mut().poll(&mut Context::from_waker(&waker_a)) else {
            return Err("reader A did not observe its committed event".into());
        };
        assert_next_observation(a?)?;
        let wakes = (
            wa.count.load(Ordering::SeqCst),
            wb.count.load(Ordering::SeqCst),
        );
        let (reads_a, reads_b) = (reads.a.1.take(), reads.b.1.take());
        assert_isolation(wakes, reads_a, reads_b);
        cb.release.notify_one();
        wb.changed.notified().await;
        assert_eq!(wb.count.load(Ordering::SeqCst), 1);
        let Poll::Ready(b) = fb.as_mut().poll(&mut Context::from_waker(&waker_b)) else {
            return Err("reader B did not advance after its own committed event".into());
        };
        let cursor = assert_next_observation(b?)?;
        verify_guard_loss(&mut worker, &reader_b, &db, &owner, &reads.b.0, cursor, &wb).await?;
        Ok::<_, Box<dyn std::error::Error>>(())
    })
    .await;
    stop.cancel();
    if result.is_err() || result.as_ref().is_ok_and(Result::is_err) {
        worker.abort();
    }
    result?
}

async fn verify_guard_loss(
    worker: &mut tokio::task::JoinHandle<
        Result<(), north_runtime::supervisor::SupervisionError<std::convert::Infallible>>,
    >,
    reader: &north_runtime::supervisor::ObservationReader<Memory>,
    db: &Memory,
    owner: &Owner,
    id: &ExecutionId,
    cursor: Cursor,
    wake: &Arc<WakeCount>,
) -> Check {
    let waker = Waker::from(Arc::clone(wake));
    let mut tail = std::pin::pin!(reader.next(owner, id, cursor));
    assert!(
        tail.as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    // Abrupt loss of the JoinSet drops guards without a terminal commit.
    let before = wake.count.load(Ordering::SeqCst);
    worker.abort();
    assert!(matches!(worker.await, Err(error) if error.is_cancelled()));
    while wake.count.load(Ordering::SeqCst) == before {
        wake.changed.notified().await;
    }
    assert!(matches!(
        tail.as_mut().poll(&mut Context::from_waker(&waker)),
        Poll::Ready(Err(north_runtime::supervisor::SupervisionError::Unknown))
    ));
    assert_eq!(db.snapshot(owner, id).await?.state(), State::Active);
    Ok(())
}

fn assert_isolation(wakes: (usize, usize), reads_a: (usize, usize), reads_b: (usize, usize)) {
    println!(
        "A wakes={} snapshots={} next={}; B wakes={} snapshots={} next={}",
        wakes.0, reads_a.0, reads_a.1, wakes.1, reads_b.0, reads_b.1
    );
    assert_eq!((wakes, reads_a, reads_b), ((1, 0), (2, 1), (0, 0)));
}

fn assert_next_observation(next: Option<(Cursor, Observation)>) -> Check<Cursor> {
    let (cursor, event) = next.ok_or("missing committed observation")?;
    assert!(matches!(event, Observation::Inference(_)));
    assert_eq!(cursor, Cursor::new(2));
    Ok(cursor)
}
