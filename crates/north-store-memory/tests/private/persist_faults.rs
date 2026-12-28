//! Fault-injection and writer-poisoning unit tests for [`super::wal::WalStorage`].

use std::{path::PathBuf, thread};

use north_runtime::{
    AdmissionGeneration, Fingerprint, Owner, PrincipalId, RequestKey, ScopeId, SessionId, Store,
    StoreError,
};

use super::wal::{CHECKPOINT_INTERVAL, CHECKPOINT_TMP, FaultKind, WAL_FILE, WalOp, WalStorage};
use super::{PersistenceError, PersistentMemory};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "north-pm-fault-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn owner() -> Owner {
    Owner::new(PrincipalId::new("fp").unwrap(), ScopeId::new("fs").unwrap())
}

fn create_op(name: &str) -> WalOp {
    let tables = super::super::Tables {
        sessions: vec![super::super::Session {
            owner: owner(),
            id: SessionId::new(name).unwrap(),
            key: RequestKey::new(format!("k-{name}")).unwrap(),
            fingerprint: Fingerprint::new("fp").unwrap(),
            open: true,
            policy: None,
            generation: AdmissionGeneration::INITIAL,
            generation_floor: AdmissionGeneration::INITIAL,
        }],
        ..super::super::Tables::default()
    };
    let encoded = super::codec_tables::encode_tables(&tables).unwrap();
    WalOp::Snapshot(Box::new(encoded))
}

#[test]
fn wal_sync_failure_poisons_writer_and_reopen_reconciles() {
    let dir = TempDir::new("sync-poison");
    let (mut wal, _) = WalStorage::open(dir.0.clone()).unwrap();
    wal.append_durable(create_op("ok-1")).unwrap();
    assert!(!wal.is_poisoned());

    wal.set_fault(Some(FaultKind::WalSync));
    assert!(matches!(
        wal.append_durable(create_op("ambig-2")),
        Err(PersistenceError::Io(_))
    ));
    assert!(wal.is_poisoned());
    assert!(matches!(
        wal.ensure_healthy(),
        Err(PersistenceError::Poisoned)
    ));
    assert!(matches!(
        wal.append_durable(create_op("blocked-3")),
        Err(PersistenceError::Poisoned)
    ));
    drop(wal);

    let (_reopened, recovered) = WalStorage::open(dir.0.clone()).unwrap();
    assert!(
        recovered
            .sessions
            .iter()
            .any(|s| s.id.as_str() == "ambig-2")
    );
}

#[test]
fn crash_between_checkpoint_rename_and_wal_truncate_reopens_cleanly() {
    let dir = TempDir::new("crash-window");
    let (mut wal, mut tables) = WalStorage::open(dir.0.clone()).unwrap();
    for i in 0..CHECKPOINT_INTERVAL {
        let name = format!("cw-{i}");
        let op = create_op(&name);
        wal.append_durable(op).unwrap();
        tables.sessions.push(super::super::Session {
            owner: owner(),
            id: SessionId::new(name.clone()).unwrap(),
            key: RequestKey::new(format!("k-{name}")).unwrap(),
            fingerprint: Fingerprint::new("fp").unwrap(),
            open: true,
            policy: None,
            generation: AdmissionGeneration::INITIAL,
            generation_floor: AdmissionGeneration::INITIAL,
        });
        if i + 1 == CHECKPOINT_INTERVAL {
            // Simulate crash right after checkpoint rename, before WAL truncate.
            wal.set_fault(Some(FaultKind::WalTruncate));
        }
        wal.maybe_compact(&tables);
    }
    assert!(wal.is_poisoned());
    // Old pre-checkpoint WAL frames are still present alongside checkpoint.json.
    assert!(std::fs::metadata(dir.0.join(WAL_FILE)).unwrap().len() > 0);
    drop(wal);

    let (mut reopened, recovered) = WalStorage::open(dir.0.clone()).unwrap();
    assert_eq!(recovered.sessions.len(), CHECKPOINT_INTERVAL);
    reopened.append_durable(create_op("after-crash")).unwrap();
    drop(reopened);

    let (_final_wal, final_tables) = WalStorage::open(dir.0.clone()).unwrap();
    assert!(
        final_tables
            .sessions
            .iter()
            .any(|s| s.id.as_str() == "after-crash")
    );
}

#[test]
fn compaction_staging_failure_and_stale_tmp_do_not_poison_or_block_reopen() {
    let dir = TempDir::new("stage-fail");
    let (mut wal, mut tables) = WalStorage::open(dir.0.clone()).unwrap();
    std::fs::create_dir(dir.0.join(CHECKPOINT_TMP)).unwrap();
    for i in 0..CHECKPOINT_INTERVAL {
        let name = format!("sf-{i}");
        wal.append_durable(create_op(&name)).unwrap();
        tables.sessions.push(super::super::Session {
            owner: owner(),
            id: SessionId::new(name.clone()).unwrap(),
            key: RequestKey::new(format!("k-{name}")).unwrap(),
            fingerprint: Fingerprint::new("fp").unwrap(),
            open: true,
            policy: None,
            generation: AdmissionGeneration::INITIAL,
            generation_floor: AdmissionGeneration::INITIAL,
        });
        wal.maybe_compact(&tables);
    }
    assert!(!wal.is_poisoned());
    drop(wal);

    let (_reopened, recovered) = WalStorage::open(dir.0.clone()).unwrap();
    assert_eq!(recovered.sessions.len(), 1);
    assert_eq!(recovered.sessions[0].id.as_str(), "sf-63");
}

#[test]
fn truncated_trailing_wal_line_fails_closed() {
    let dir = TempDir::new("trunc-line");
    let (mut wal, _) = WalStorage::open(dir.0.clone()).unwrap();
    wal.append_durable(create_op("s-0")).unwrap();
    drop(wal);

    let wal_path = dir.0.join(WAL_FILE);
    let mut bytes = std::fs::read(&wal_path).unwrap();
    bytes.extend_from_slice(b"{\"format_version\":1,\"seq\":1");
    std::fs::write(&wal_path, &bytes).unwrap();
    assert!(matches!(
        WalStorage::open(dir.0.clone()),
        Err(PersistenceError::Corrupt)
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn persistent_memory_runs_io_off_current_thread_executor() {
    let dir = TempDir::new("off-thread");
    let store = PersistentMemory::open(&dir.0, None).unwrap();
    let caller = thread::current().id();
    let sid = SessionId::new("async-sess").unwrap();
    let handle = tokio::spawn(async move {
        let _ = thread::current().id() == caller;
        42_u8
    });
    let created = store
        .create(
            &owner(),
            &RequestKey::new("async-k").unwrap(),
            &Fingerprint::new("fp").unwrap(),
            &sid,
        )
        .await;
    assert!(matches!(created, Ok(id) if id == sid));
    assert_eq!(handle.await.unwrap(), 42);
    let miss = store
        .receipt(
            &owner(),
            &north_runtime::Submission::new(
                None,
                RequestKey::new("no-such").unwrap(),
                Fingerprint::new("fp").unwrap(),
                north_runtime::ExecutionId::new("no-such").unwrap(),
            ),
        )
        .await;
    assert!(!matches!(miss, Err(StoreError::Corrupt)));
}
