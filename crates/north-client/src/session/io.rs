//! Internal frame dispatch, classification, and bounded early-event buffering.

use super::NorthClient;
use crate::clock::ClientClock;
use crate::delivery::{ConfirmToken, DeliveryItem, DeliveryRecovery, EventDelivery};
use crate::errors::{ClientCoreError, ProtocolRejection};
use north_domain::{Envelope, Frame, FrameId, NorthDomain, Request, Response, encoded_len_limited};
use raep_client::{CancelSafeRead, Carrier, Correlated, Delivery, Processed};

enum Classified {
    Ignore,
    Item(DeliveryItem),
}

impl<C: Carrier<NorthDomain>, K: ClientClock> NorthClient<C, K> {
    pub(super) fn require_attachment(
        &self,
    ) -> Result<&north_domain::Attachment, ClientCoreError<C::Error>> {
        self.inner.attachment().ok_or(ClientCoreError::NotAttached)
    }

    pub(super) async fn send_req(
        &mut self,
        request: Request,
    ) -> Result<FrameId, ClientCoreError<C::Error>> {
        let now = self.clock.now_millis()?;
        self.inner
            .send(Envelope::new(FrameId::generate(), now, (), request))
            .await
            .map_err(ClientCoreError::Send)
    }

    pub(super) fn pop_early(&mut self) -> Option<EventDelivery> {
        let item = self.early.pop_front()?;
        let size = north_domain::encoded_len(&item.envelope).unwrap_or(0);
        self.early_bytes = self.early_bytes.saturating_sub(size);
        Some(item)
    }

    fn push_early(&mut self, event: EventDelivery) -> Result<(), ClientCoreError<C::Error>> {
        if self.early.len() >= self.config.max_early_events().get() {
            return Err(ClientCoreError::Limit("early event count exceeded"));
        }
        let remaining = self
            .config
            .max_early_bytes()
            .get()
            .saturating_sub(self.early_bytes);
        let size = match encoded_len_limited(&event.envelope, remaining) {
            Ok(size) => size,
            Err(north_domain::EncodingError::Limit) => {
                return Err(ClientCoreError::Limit("early event byte budget exceeded"));
            }
            Err(north_domain::EncodingError::Invalid(_)) => {
                return Err(ClientCoreError::Protocol("unencodable event envelope"));
            }
        };
        let total = self
            .early_bytes
            .checked_add(size)
            .ok_or(ClientCoreError::Limit("early event byte budget overflow"))?;
        self.early_bytes = total;
        self.early.push_back(event);
        Ok(())
    }

    pub(super) async fn wait_reply(
        &mut self,
        expected: &FrameId,
    ) -> Result<Response, ClientCoreError<C::Error>> {
        loop {
            let item = self
                .read_wire()
                .await?
                .ok_or(ClientCoreError::EndOfStream)?;
            match item {
                DeliveryItem::Response { request, envelope } if &request == expected => {
                    return match envelope.message {
                        Response::Rejected(error) => {
                            Err(ClientCoreError::Rejected(ProtocolRejection::from(error)))
                        }
                        other => Ok(other),
                    };
                }
                DeliveryItem::Event(event) => {
                    self.push_early(*event)?;
                }
                DeliveryItem::Control(_) => {}
                DeliveryItem::Response { .. } => {
                    return Err(ClientCoreError::Protocol("unexpected response correlation"));
                }
                DeliveryItem::Recovery(_) => {
                    return Err(ClientCoreError::Protocol(
                        "stream recovery interrupted pending reply",
                    ));
                }
            }
        }
    }

    pub(super) async fn read_wire(
        &mut self,
    ) -> Result<Option<DeliveryItem>, ClientCoreError<C::Error>> {
        loop {
            let Some(processed) = self
                .inner
                .receive()
                .await
                .map_err(ClientCoreError::Receive)?
            else {
                return Ok(None);
            };
            if let Classified::Item(item) = Self::classify(processed)? {
                return Ok(Some(item));
            }
        }
    }

    pub(super) async fn read_wire_selectable(
        &mut self,
    ) -> Result<Option<DeliveryItem>, ClientCoreError<C::Error>>
    where
        C: CancelSafeRead<NorthDomain>,
    {
        loop {
            let Some(processed) = self
                .inner
                .receive_selectable()
                .await
                .map_err(ClientCoreError::Receive)?
            else {
                return Ok(None);
            };
            if let Classified::Item(item) = Self::classify(processed)? {
                return Ok(Some(item));
            }
        }
    }

    fn classify(
        processed: Processed<NorthDomain>,
    ) -> Result<Classified, ClientCoreError<C::Error>> {
        match processed.delivery {
            Delivery::Duplicate { .. }
            | Delivery::Expired { .. }
            | Delivery::StaleGeneration { .. } => Ok(Classified::Ignore),
            Delivery::Gap { resume_from, next } => Ok(Classified::Item(DeliveryItem::Recovery(
                DeliveryRecovery::Gap { resume_from, next },
            ))),
            Delivery::ReplayExpired { resume_from } => {
                match (processed.frame, processed.correlation) {
                    (Frame::Response(envelope), Correlated::Answer { request, .. }) => {
                        Ok(Classified::Item(DeliveryItem::Response {
                            request,
                            envelope: Box::new(envelope),
                        }))
                    }
                    _ => Ok(Classified::Item(DeliveryItem::Recovery(
                        DeliveryRecovery::ReplayExpired { resume_from },
                    ))),
                }
            }
            Delivery::Interrupted => Ok(Classified::Item(DeliveryItem::Recovery(
                DeliveryRecovery::Interrupted,
            ))),
            Delivery::Deliver { sequence } => {
                let generation = processed.generation;
                let correlation = processed.correlation.clone();
                let Frame::Event(envelope) = processed.frame.clone() else {
                    return Err(ClientCoreError::Protocol(
                        "sequenced delivery carried non-event frame",
                    ));
                };
                let confirm = ConfirmToken::new(sequence, generation, processed);
                Ok(Classified::Item(DeliveryItem::Event(Box::new(
                    EventDelivery {
                        envelope,
                        correlation,
                        confirm,
                    },
                ))))
            }
            Delivery::Unsequenced => match (processed.frame, processed.correlation) {
                (Frame::Response(envelope), Correlated::Answer { request, .. }) => {
                    Ok(Classified::Item(DeliveryItem::Response {
                        request,
                        envelope: Box::new(envelope),
                    }))
                }
                (Frame::Control(envelope), _) => {
                    Ok(Classified::Item(DeliveryItem::Control(Box::new(envelope))))
                }
                _ => Err(ClientCoreError::Protocol(
                    "unsequenced frame did not match response or control",
                )),
            },
        }
    }
}
