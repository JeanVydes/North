//! Finish the one-shot session without changing the command's result.
use super::{Cleanup, Error, Exchange, fresh, invoke, send, timestamp};
use raep_client::{Carrier, Client};
use raep_types::{CloseRequest, InvocationId, Request, Response};
use tokio::time::{Instant, timeout_at};

impl<C: Carrier> Exchange<C> {
    // Cleanup shares the original deadline, but cannot change a known outcome.
    pub(crate) async fn finish(mut self, deadline: Instant) -> Result<Cleanup, Error<C::Error>> {
        let cleanup = timeout_at(deadline, async {
            let closed = close(&mut self.client).await;
            let shutdown = self.client.shutdown().await;
            closed.is_ok() && shutdown.is_ok()
        })
        .await;
        self.result?;
        Ok(match cleanup {
            Ok(true) => Cleanup::Complete,
            Ok(false) | Err(_) => Cleanup::Incomplete,
        })
    }
}

// This client only attaches to sessions it creates for one command.
async fn close<C: Carrier>(client: &mut Client<C>) -> Result<(), Error<C::Error>> {
    let Some(binding) = client
        .attachment()
        .filter(|binding| fresh(binding))
        .cloned()
    else {
        return Ok(());
    };
    // RAEP skips absent or already acknowledged cursors. Only confirmed events count.
    let ack = client.acknowledge_confirmed(timestamp()?).await;
    let request = Request::Close(CloseRequest {
        attachment: binding.attachment,
        invocation: InvocationId::generate(),
    });
    let id = send(client, request).await?;
    match invoke::answer(client, &id).await? {
        Response::Closed(session) if session == binding.session => {
            ack.map(|_| ()).map_err(Error::from)
        }
        _ => Err(Error::Protocol),
    }
}

#[cfg(test)]
mod tests;
