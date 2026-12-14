//! Inspect the committed transaction, then either exit or delegate exactly once.
use super::{Boot, Check, FixturePort, Host, NEW, OLD};
use crate::store::journal_fixture::{receipts, sql};
use raep_ports::{ExecutionControl, InvocationContext, RuntimeError, RuntimeFuture};
use raep_types::{ExecutionId, Message, SessionId};
use rusqlite::params;
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Callback {
    Excluded,
    Started,
    Unexpected,
}

pub(super) struct Control {
    host: Arc<Host>,
    port: Arc<FixturePort>,
    barrier: Option<PathBuf>,
    seen: Mutex<Vec<Callback>>,
}

impl Control {
    pub(super) fn new(host: Arc<Host>, boot: &Boot, root: &Path, port: Arc<FixturePort>) -> Self {
        Self {
            host,
            port,
            barrier: matches!(boot, Boot::Reserve).then(|| root.join("barrier")),
            seen: Mutex::default(),
        }
    }

    pub(super) fn callbacks(&self) -> Vec<Callback> {
        self.seen.lock().expect("callback lock").clone()
    }
}

impl ExecutionControl for Control {
    fn submit<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        session: &'a SessionId,
        message: Message,
    ) -> RuntimeFuture<'a, ExecutionId> {
        Box::pin(async move {
            if let Some(path) = self.barrier.clone() {
                assert_eq!(ctx.invocation().as_str(), OLD);
                reserved(&self.port, session)
                    .await
                    .expect("reservation not committed");
                let id = session.clone();
                tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                    let mut file = File::create_new(path)?;
                    file.write_all(id.as_str().as_bytes())?;
                    file.sync_all()
                })
                .await
                .expect("barrier worker")
                .expect("barrier capture");
                // No Drop, host admission, socket I/O, lease release or protocol settlement.
                std::process::exit(0);
            }
            let result = self.host.submit(ctx, session, message).await;
            let observed = match (ctx.invocation().as_str(), &result) {
                (OLD, Err(RuntimeError::Conflict { .. })) => Callback::Excluded,
                (NEW, Ok(_)) => Callback::Started,
                _ => Callback::Unexpected,
            };
            self.seen.lock().expect("callback lock").push(observed);
            result
        })
    }

    fn cancel<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        id: &'a ExecutionId,
    ) -> RuntimeFuture<'a, ()> {
        self.host.cancel(ctx, id)
    }
}

pub(super) async fn reserved(port: &FixturePort, id: &SessionId) -> Check {
    let session = id.clone();
    port.work(move |journal| journal.write(|tx, _| {
        let key = journal.key(&session);
        let inputs = receipts::prepared(tx, key, 1)?;
        let [pending] = inputs.as_slice() else { return Err(super::super::super::invalid("missing prepared submission")) };
        assert_eq!(pending.key.invocation().as_str(), OLD);
        let [p,s,id] = key;
        let valid: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM bridge_markers m JOIN resources r USING(principal,scope,session)
             WHERE m.principal=? AND m.scope=? AND m.session=? AND m.invocation=?
             AND m.raep_fingerprint=? AND m.phase='fresh' AND m.execution IS NULL
             AND m.token=r.token AND m.holder=r.holder)
             AND NOT EXISTS(SELECT 1 FROM executions)",
            params![p,s,id,OLD,pending.fingerprint.as_bytes()], |r|r.get(0)
        ).map_err(|e|sql(&e))?;
        assert!(valid);
        Ok(())
    })).await?;
    Ok(())
}

pub(super) async fn sealed(
    port: &FixturePort,
    id: &SessionId,
    expected: Option<ExecutionId>,
) -> Check {
    let session = id.clone();
    port.work(move |journal| {
        journal.write(|tx, _| {
            let [p, s, id] = journal.key(&session);
            let (excluded, count): (bool, i64) = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM bridge_markers m
             WHERE m.principal=? AND m.scope=? AND m.session=? AND m.invocation=?
             AND m.phase='sealed' AND m.execution IS NULL
             AND NOT EXISTS(SELECT 1 FROM executions e WHERE e.request=m.request)),
             (SELECT count(*) FROM executions)",
                    params![p, s, id, OLD],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|e| sql(&e))?;
            assert!(excluded);
            assert_eq!(count, i64::from(expected.is_some()));
            if let Some(execution) = expected {
                let completed: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM bridge_markers m JOIN executions e
                 USING(principal,scope,session,request,fingerprint,execution)
                 WHERE m.principal=? AND m.scope=? AND m.session=? AND m.invocation=?
                 AND m.execution=? AND m.phase='consumed' AND e.state='completed')",
                        params![p, s, id, NEW, execution.as_str()],
                        |r| r.get(0),
                    )
                    .map_err(|e| sql(&e))?;
                assert!(completed);
            }
            Ok(())
        })
    })
    .await?;
    Ok(())
}
