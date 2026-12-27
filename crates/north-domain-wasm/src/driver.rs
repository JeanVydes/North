//! Single `spawn_local` owner driving `Client<NorthDomain, BrowserCarrier<NorthDomain>>`.
//!
//! Sequenced `Delivery::Deliver` events are never confirmed before the
//! application processes them: `next_frame()` returns a classified frame and
//! only an explicit, contiguous FIFO `confirm_processed(ack_token)` advances
//! the confirmed cursor. `ConfirmationBackpressure` is reported as a
//! recoverable error while keeping the driver alive so pending deliveries can
//! be confirmed (`102-01`). Duplicate, expired, and stale-generation frames are
//! dropped internally, while recovery states (`gap`, `replay_expired`,
//! `interrupted`) are surfaced explicitly (`102-02`). Closing drops unconfirmed
//! entries without confirming.
use super::errors::{encode_error, next_error, send_error, shutdown_error};
use super::protocol::{DeliveryAction, classify_delivery, is_recoverable_next_error};
use futures_channel::{mpsc, oneshot};
use futures_util::{
    StreamExt,
    future::{Either, select},
};
use north_domain::{Envelope, NorthDomain, Request};
use raep_client::{Client, NextError, Processed};
use raep_web::BrowserCarrier;
use std::collections::VecDeque;

pub(super) const CONFIRM_WINDOW: usize = 16;

pub(super) type WireClient = Client<NorthDomain, BrowserCarrier<NorthDomain>>;
pub(super) type WireResult<T> = Result<T, String>;

pub(super) struct DeliveryPayload {
    pub(super) kind: &'static str,
    pub(super) frame_json: Option<String>,
    pub(super) ack_token: Option<String>,
    pub(super) resume_from: Option<String>,
    pub(super) next_sequence: Option<String>,
}

impl DeliveryPayload {
    fn framed(kind: &'static str, frame_json: String, ack_token: Option<String>) -> Self {
        Self {
            kind,
            frame_json: Some(frame_json),
            ack_token,
            resume_from: None,
            next_sequence: None,
        }
    }

    fn recovery(kind: &'static str, resume_from: Option<u64>, next_sequence: Option<u64>) -> Self {
        Self {
            kind,
            frame_json: None,
            ack_token: None,
            resume_from: resume_from.map(|v| v.to_string()),
            next_sequence: next_sequence.map(|v| v.to_string()),
        }
    }
}

pub(super) enum Command {
    Send {
        envelope: Box<Envelope<Request>>,
        ack: oneshot::Sender<WireResult<String>>,
    },
    Next {
        ack: oneshot::Sender<WireResult<Option<DeliveryPayload>>>,
    },
    Confirm {
        token: String,
        ack: oneshot::Sender<WireResult<()>>,
    },
    Close {
        ack: oneshot::Sender<WireResult<()>>,
    },
}

struct OwnerState {
    client: WireClient,
    pending_next: Option<oneshot::Sender<WireResult<Option<DeliveryPayload>>>>,
    pending_confirms: VecDeque<(String, Processed<NorthDomain>)>,
}

impl OwnerState {
    fn queue_next(
        &mut self,
        waiter: oneshot::Sender<WireResult<Option<DeliveryPayload>>>,
        outcome: Result<Option<Processed<NorthDomain>>, NextError<raep_web::WebError>>,
    ) -> bool {
        match outcome {
            Ok(Some(processed)) => match classify_delivery(&processed.delivery) {
                DeliveryAction::Deliver { sequence } => {
                    match serde_json::to_string(&processed.frame) {
                        Ok(frame_json) => {
                            let token = sequence.to_string();
                            self.pending_confirms.push_back((token.clone(), processed));
                            let _ = waiter.send(Ok(Some(DeliveryPayload::framed(
                                "deliver",
                                frame_json,
                                Some(token),
                            ))));
                            true
                        }
                        Err(err) => {
                            let _ = waiter.send(Err(encode_error("protocol", &err.to_string())));
                            false
                        }
                    }
                }
                DeliveryAction::Unsequenced => match serde_json::to_string(&processed.frame) {
                    Ok(frame_json) => {
                        let _ = waiter.send(Ok(Some(DeliveryPayload::framed(
                            "unsequenced",
                            frame_json,
                            None,
                        ))));
                        true
                    }
                    Err(err) => {
                        let _ = waiter.send(Err(encode_error("protocol", &err.to_string())));
                        false
                    }
                },
                DeliveryAction::Ignore => {
                    self.pending_next = Some(waiter);
                    true
                }
                DeliveryAction::Gap { resume_from, next } => {
                    let _ = waiter.send(Ok(Some(DeliveryPayload::recovery(
                        "gap",
                        Some(resume_from),
                        Some(next),
                    ))));
                    true
                }
                DeliveryAction::ReplayExpired { resume_from } => {
                    let _ = waiter.send(Ok(Some(DeliveryPayload::recovery(
                        "replay_expired",
                        Some(resume_from),
                        None,
                    ))));
                    true
                }
                DeliveryAction::Interrupted => {
                    let _ = waiter.send(Ok(Some(DeliveryPayload::recovery(
                        "interrupted",
                        None,
                        None,
                    ))));
                    true
                }
            },
            Ok(None) => {
                let _ = waiter.send(Ok(None));
                false
            }
            Err(err) => {
                let keep_open = is_recoverable_next_error(&err);
                let _ = waiter.send(Err(next_error(&err)));
                keep_open
            }
        }
    }

    fn confirm(&mut self, token: &str) -> WireResult<()> {
        let Some((expected, processed)) = self.pending_confirms.front() else {
            return Err(encode_error("protocol", "no pending event to confirm"));
        };
        if expected != token {
            return Err(encode_error(
                "protocol",
                "confirmation must match oldest unconfirmed delivery token",
            ));
        }
        self.client
            .confirm_processed(processed)
            .map_err(|err| encode_error("protocol", &err.to_string()))?;
        let _ = self.pending_confirms.pop_front();
        Ok(())
    }

    async fn handle(&mut self, cmd: Option<Command>) -> bool {
        match cmd {
            Some(Command::Send { envelope, ack }) => {
                let reply = self
                    .client
                    .send(*envelope)
                    .await
                    .map(|id| id.as_str().to_owned())
                    .map_err(|err| send_error(&err));
                let _ = ack.send(reply);
                true
            }
            Some(Command::Next { ack }) => {
                if self.pending_next.is_some() {
                    let _ = ack.send(Err(encode_error("protocol", "concurrent next_frame call")));
                } else {
                    self.pending_next = Some(ack);
                }
                true
            }
            Some(Command::Confirm { token, ack }) => {
                let _ = ack.send(self.confirm(&token));
                true
            }
            Some(Command::Close { ack }) => {
                if let Some(waiter) = self.pending_next.take() {
                    let _ = waiter.send(Ok(None));
                }
                self.pending_confirms.clear();
                let reply = self
                    .client
                    .shutdown()
                    .await
                    .map_err(|err| shutdown_error(&err));
                let _ = ack.send(reply);
                false
            }
            None => {
                if let Some(waiter) = self.pending_next.take() {
                    let _ = waiter.send(Ok(None));
                }
                self.pending_confirms.clear();
                let _ = self.client.shutdown().await;
                false
            }
        }
    }
}

pub(super) async fn drive_client(client: WireClient, mut cmd_rx: mpsc::Receiver<Command>) {
    let mut state = OwnerState {
        client,
        pending_next: None,
        pending_confirms: VecDeque::with_capacity(CONFIRM_WINDOW),
    };
    let mut open = true;
    while open {
        if state.pending_next.is_some() {
            // `BrowserCarrier` implements `CancelSafeRead`, so dropping the
            // pending `receive_selectable()` future to serve `Send`, `Confirm`,
            // or `Close` never loses or reorders buffered frames.
            let next_outcome = {
                let read = std::pin::pin!(state.client.receive_selectable());
                let cmd = std::pin::pin!(cmd_rx.next());
                match select(read, cmd).await {
                    Either::Left((outcome, _)) => Ok(outcome),
                    Either::Right((command, _)) => Err(command),
                }
            };
            match next_outcome {
                Ok(outcome) => {
                    if let Some(waiter) = state.pending_next.take() {
                        open = state.queue_next(waiter, outcome);
                    }
                }
                Err(command) => {
                    open = state.handle(command).await;
                }
            }
        } else {
            open = state.handle(cmd_rx.next().await).await;
        }
    }
}
