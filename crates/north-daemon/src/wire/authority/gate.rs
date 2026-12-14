//! Delay real callbacks, never substitute a grant or a host mutation.
use super::Host;
use raep_ports::{ExecutionControl, InvocationContext, ResourceAccess, RuntimeFuture};
use raep_types::{ExecutionId, Message, Principal, ResourceRef, ResourceResult, SessionId};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::sync::Notify;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Window {
    Membership,
    Admitted,
}

/// Per-server one-shot. The second controller must not park on a duplicate.
/// `notify_one` retains a permit even when the other future hasn't polled yet.
pub(super) struct Gate {
    host: Arc<Host>,
    pub(super) window: Window,
    armed: AtomicBool,
    arrived: Notify,
    release: Notify,
    entries: AtomicUsize,
}

impl Gate {
    pub(super) fn new(host: Arc<Host>, window: Window) -> Self {
        Self {
            host,
            window,
            armed: AtomicBool::new(true),
            arrived: Notify::new(),
            release: Notify::new(),
            entries: AtomicUsize::new(0),
        }
    }

    pub(super) async fn parked(&self) {
        self.arrived.notified().await;
    }

    pub(super) fn resume(&self) {
        self.release.notify_one();
    }

    pub(super) fn entries(&self) -> usize {
        self.entries.load(Ordering::SeqCst)
    }

    async fn pause(&self, at: Window) {
        if self.window == at && self.armed.swap(false, Ordering::SeqCst) {
            self.arrived.notify_one();
            self.release.notified().await;
        }
    }
}

impl ResourceAccess for Gate {
    fn belongs_to<'a>(
        &'a self,
        principal: &'a Principal,
        session: &'a SessionId,
        resource: &'a ResourceRef,
    ) -> RuntimeFuture<'a, bool> {
        Box::pin(async move {
            let member = self.host.belongs_to(principal, session, resource).await?;
            if member && matches!(resource, ResourceRef::Execution(_)) {
                self.pause(Window::Membership).await;
            }
            Ok(member)
        })
    }

    fn resolve<'a>(
        &'a self,
        principal: &'a Principal,
        resource: &'a ResourceRef,
    ) -> RuntimeFuture<'a, ResourceResult> {
        self.host.resolve(principal, resource)
    }
}

impl ExecutionControl for Gate {
    fn submit<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        session: &'a SessionId,
        message: Message,
    ) -> RuntimeFuture<'a, ExecutionId> {
        self.host.submit(ctx, session, message)
    }

    fn cancel<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        id: &'a ExecutionId,
    ) -> RuntimeFuture<'a, ()> {
        self.entries.fetch_add(1, Ordering::SeqCst);
        let effect = self.host.cancel(ctx, id);
        Box::pin(async move {
            self.pause(Window::Admitted).await;
            effect.await
        })
    }
}
