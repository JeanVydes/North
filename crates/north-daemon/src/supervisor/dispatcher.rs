//! Drives bounded ingress and drains each owned execution at shutdown.

use north_runtime::{Admission, ExecutionId, Owner, Prompt, Store, Submission};
use std::sync::Arc;
use tokio::{sync::mpsc, task::JoinSet};
use tokio_util::sync::CancellationToken;

use super::{Shared, Submit, Supervised, SupervisionError, Supervisor, execution, oneshot};
use crate::provider::Provider;

impl Supervisor {
    pub(crate) async fn submit(
        &self,
        owner: &Owner,
        request: Submission,
        prompt: Prompt,
    ) -> Supervised<ExecutionId> {
        self.enqueue(
            owner,
            request,
            prompt,
            #[cfg(test)]
            None,
        )
        .await
    }

    pub(super) async fn enqueue(
        &self,
        owner: &Owner,
        request: Submission,
        prompt: Prompt,
        #[cfg(test)] ticket: Option<super::guarded::Ticket>,
    ) -> Supervised<ExecutionId> {
        self.shared.authorize(owner)?;
        #[cfg(test)]
        if self.is_guarded() != ticket.is_some() {
            return Err(SupervisionError::Unknown);
        }
        let lease = match Arc::clone(&self.shared.capacity).try_acquire_owned() {
            Ok(lease) => lease,
            Err(_) if self.inbox.is_closed() => return Err(SupervisionError::Closed),
            Err(_) => {
                #[cfg(test)]
                if let Some(ticket) = ticket {
                    return ticket.reconcile(&self.shared, owner.clone(), request).await;
                }
                let owner = owner.clone();
                return self
                    .shared
                    .access(move |store| store.receipt(&owner, &request))
                    .await?
                    .ok_or(SupervisionError::Limit);
            }
        };
        let (reply, receipt) = oneshot::channel();
        let submit = Submit {
            #[cfg(test)]
            ticket,
            owner: owner.clone(),
            request,
            prompt,
            lease,
            reply,
        };
        self.inbox.try_send(submit).map_err(|error| match error {
            mpsc::error::TrySendError::Closed(_) => SupervisionError::Closed,
            mpsc::error::TrySendError::Full(_) => SupervisionError::Limit,
        })?;
        receipt.await.map_err(|_| SupervisionError::Unknown)?
    }
}

struct ActiveRun {
    owner: Arc<Shared>,
    id: ExecutionId,
}

impl Drop for ActiveRun {
    fn drop(&mut self) {
        if let Ok(mut active) = self.owner.active.lock() {
            active.remove(&self.id);
        }
        self.owner.changed.notify_waiters();
    }
}

pub(super) async fn drive(
    shared: Arc<Shared>,
    provider: Arc<Provider>,
    mut inbox: mpsc::Receiver<Submit>,
    stop: CancellationToken,
) -> Supervised<()> {
    let mut running = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            Some(done) = running.join_next(), if !running.is_empty() => {
                if !matches!(done, Ok(Ok(()))) {
                    eprintln!("northd: an execution could not confirm its settlement");
                }
            },
            command = inbox.recv() => match command {
                Some(submit) => dispatch(&shared, &provider, &stop, &mut running, submit).await,
                None => break,
            },
        }
    }
    inbox.close();
    drop(inbox);
    stop.cancel();
    let mut failure = None;
    while let Some(done) = running.join_next().await {
        if let Err(error) = done
            .map_err(SupervisionError::from)
            .and_then(std::convert::identity)
            && failure.is_none()
        {
            failure = Some(error);
        }
    }
    failure.map_or(Ok(()), Err)
}

async fn dispatch(
    shared: &Arc<Shared>,
    provider: &Arc<Provider>,
    stop: &CancellationToken,
    running: &mut JoinSet<Supervised<()>>,
    submit: Submit,
) {
    let Submit {
        owner,
        request,
        #[cfg(test)]
        ticket,
        prompt,
        lease,
        reply,
    } = submit;
    let caller = owner.clone();
    let admission = async {
        #[cfg(test)]
        if let Some(ticket) = ticket {
            return ticket.admit(shared, caller, request).await;
        }
        shared
            .access(move |store| store.admit(&caller, &request))
            .await
    }
    .await;
    match admission {
        Ok(Admission::Fresh(id)) => {
            let token = stop.child_token();
            if let Ok(mut active) = shared.active.lock() {
                active.insert(id.clone(), token.clone());
            } else {
                let _ = reply.send(Err(SupervisionError::Unknown));
                return;
            }
            let guard = ActiveRun {
                owner: Arc::clone(shared),
                id: id.clone(),
            };
            let provider = Arc::clone(provider);
            running.spawn(async move {
                let result =
                    execution::run(&guard.owner, &provider, &owner, &guard.id, prompt, &token)
                        .await;
                drop(guard);
                drop(lease);
                result
            });
            let _ = reply.send(Ok(id));
        }
        Ok(Admission::Replay(id)) => {
            let _ = reply.send(Ok(id));
        }
        Err(error) => {
            let _ = reply.send(Err(error));
        }
    }
}
