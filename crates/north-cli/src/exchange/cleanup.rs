//! Finish one proven disposable session without changing the command's outcome.
use super::session::{send, timestamp};
use super::{Error, Exchange, invoke};
use north_domain::NorthDomain;
use north_domain::{
    Attachment, AttachmentId, CloseRequest, InvocationId, Request, Response, SessionId,
};
use raep_client::{Carrier, Client, NextError, SendError};
use std::fmt;
use tokio::time::{Instant, timeout_at};

pub(super) struct OwnedSession {
    session: SessionId,
    attachment: AttachmentId,
    close: bool,
}

impl OwnedSession {
    pub(super) fn created(binding: &Attachment) -> Self {
        Self {
            session: binding.session.clone(),
            attachment: binding.attachment.clone(),
            close: true,
        }
    }

    pub(super) fn reattached(binding: &Attachment) -> Self {
        Self {
            session: binding.session.clone(),
            attachment: binding.attachment.clone(),
            close: false,
        }
    }

    pub(super) fn keep(&mut self) {
        self.close = false;
    }

    pub(super) fn matches(&self, binding: &Attachment) -> bool {
        self.session == binding.session && self.attachment == binding.attachment
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    Deadline,
    Transport,
    Protocol,
    Rejected,
    Local,
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Deadline => "deadline",
            Self::Transport => "transport",
            Self::Protocol => "protocol",
            Self::Rejected => "rejected",
            Self::Local => "local preparation",
        })
    }
}

#[derive(Default)]
pub(crate) struct Cleanup {
    pub(crate) ack: Option<Cause>,
    pub(crate) close: Option<Cause>,
    pub(crate) shutdown: Option<Cause>,
}

impl<C: Carrier<NorthDomain>> Exchange<C> {
    pub(crate) async fn finish(
        mut self,
        deadline: Instant,
    ) -> (Result<(), Error<C::Error>>, Cleanup) {
        let report = self.finish_cleanup(deadline).await;
        (self.result, report)
    }

    async fn finish_cleanup(&mut self, deadline: Instant) -> Cleanup {
        let mut report = Cleanup::default();
        // A cumulative ACK would cover every locally confirmed event,
        // including buffered events that were never delivered because the
        // command failed while writing them. Closing could also consume and
        // acknowledge racing events. In that case only transport shutdown is
        // attempted; no ACK or Close is sent.
        if !self.undelivered
            && let Some(owned) = self.owned.as_ref()
        {
            if current(&self.client, owned) {
                report.ack = until(deadline, ack(&mut self.client)).await.err();
                // Never send Close after a failed ACK. A carrier send failure
                // disconnects the client; local failures are also left unretried.
                // A reattached or explicitly kept session is never closed.
                if report.ack.is_none() && owned.close && current(&self.client, owned) {
                    match close(&mut self.client, owned, deadline).await {
                        Err(CloseFailure::Ack(cause)) => report.ack = Some(cause),
                        Err(CloseFailure::Close(cause)) => report.close = Some(cause),
                        Ok(()) => {}
                    }
                }
            } else {
                report.close = Some(Cause::Protocol);
            }
        }
        report.shutdown = until(deadline, async {
            self.client.shutdown().await.map_err(|_| Cause::Transport)
        })
        .await
        .err();
        report
    }
}

async fn until<T, E: From<Cause>>(
    deadline: Instant,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    if Instant::now() >= deadline {
        return Err(Cause::Deadline.into());
    }
    timeout_at(deadline, work)
        .await
        .map_err(|_| E::from(Cause::Deadline))?
}

fn current<C: Carrier<NorthDomain>>(client: &Client<NorthDomain, C>, owned: &OwnedSession) -> bool {
    client
        .attachment()
        .is_some_and(|binding| owned.matches(binding))
}

async fn ack<C: Carrier<NorthDomain>>(client: &mut Client<NorthDomain, C>) -> Result<(), Cause> {
    let at = timestamp::<C::Error>().map_err(|_| Cause::Local)?;
    client
        .acknowledge_confirmed(at)
        .await
        .map(|_| ())
        .map_err(|error| send_cause(&error))
}

fn send_cause<E: std::error::Error>(error: &SendError<E>) -> Cause {
    match error {
        SendError::Carrier(_) => Cause::Transport,
        SendError::Client(_) => Cause::Protocol,
    }
}

enum CloseFailure {
    Ack(Cause),
    Close(Cause),
}

impl From<Cause> for CloseFailure {
    fn from(cause: Cause) -> Self {
        Self::Close(cause)
    }
}

async fn close<C: Carrier<NorthDomain>>(
    client: &mut Client<NorthDomain, C>,
    owned: &OwnedSession,
    deadline: Instant,
) -> Result<(), CloseFailure> {
    let request = Request::Close(CloseRequest {
        attachment: owned.attachment.clone(),
        invocation: InvocationId::generate(),
    });
    let id = until(deadline, async {
        send(client, request).await.map_err(close_cause)
    })
    .await?;
    let mut phase = invoke::AnswerPhase::Receive;
    let response = until(deadline, async {
        invoke::answer(client, &id, |current| phase = current)
            .await
            .map_err(close_cause)
    })
    .await;
    match response {
        Ok(Response::Closed(session)) if session == owned.session => Ok(()),
        Ok(_) => Err(Cause::Protocol.into()),
        Err(CloseFailure::Close(cause)) if matches!(phase, invoke::AnswerPhase::Acknowledge) => {
            Err(CloseFailure::Ack(cause))
        }
        Err(error) => Err(error),
    }
}

fn close_cause<E: std::error::Error + 'static>(error: Error<E>) -> CloseFailure {
    match error {
        Error::Acknowledge(error) => CloseFailure::Ack(send_cause(&error)),
        Error::Send(error) => send_cause(&error).into(),
        Error::Receive(NextError::Carrier(_)) | Error::EndOfStream => Cause::Transport.into(),
        Error::Rejected(_) | Error::ExtensionRejected => Cause::Rejected.into(),
        Error::Clock => Cause::Local.into(),
        _ => Cause::Protocol.into(),
    }
}

#[cfg(test)]
#[path = "../../tests/private/cleanup.rs"]
mod tests;
