//! Classified inbound deliveries and single-use post-application confirmation tokens.

use north_domain::{Control, Envelope, Event, FrameId, NorthDomain, Response};
use raep_client::{Correlated, Processed};

/// Non-`Clone`, single-use capability proving a consumer processed one sequenced delivery.
///
/// Dropping a [`ConfirmToken`] without passing it to [`crate::NorthClient::confirm`]
/// leaves the event unconfirmed on the client and server, preserving at-least-once
/// redelivery on reconnect.
pub struct ConfirmToken {
    sequence: u64,
    generation: u64,
    processed: Processed<NorthDomain>,
}

impl std::fmt::Debug for ConfirmToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ConfirmToken")
            .field("sequence", &self.sequence)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl ConfirmToken {
    pub(crate) fn new(sequence: u64, generation: u64, processed: Processed<NorthDomain>) -> Self {
        Self {
            sequence,
            generation,
            processed,
        }
    }

    /// Stream sequence covered by this confirmation token.
    #[must_use]
    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    /// Stream generation this delivery belongs to.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn into_processed(self) -> Processed<NorthDomain> {
        self.processed
    }
}

/// One sequenced event delivered to the application with its confirmation token.
///
/// Process `envelope` completely before calling `client.confirm(confirm)`.
pub struct EventDelivery {
    /// Decoded event envelope preserving exact session, stream, and sequence metadata.
    pub envelope: Envelope<Event>,
    /// Correlation status against any pending outbound request.
    pub correlation: Correlated,
    /// Single-use post-application confirmation token for this exact delivery.
    pub confirm: ConfirmToken,
}

impl EventDelivery {
    /// Stream sequence of this delivered event.
    #[must_use]
    pub fn sequence(&self) -> u64 {
        self.envelope.header.metadata.position.sequence.get()
    }
}

/// Explicit recovery condition reported when the ordered stream cannot continue directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryRecovery {
    /// The stream skipped one or more sequences.
    Gap {
        /// Last application-confirmed sequence to resume from.
        resume_from: u64,
        /// Next sequence actually observed.
        next: u64,
    },
    /// The requested replay range is no longer retained by the server.
    ReplayExpired {
        /// Last application-confirmed sequence.
        resume_from: u64,
    },
    /// The server stopped the reader without discarding the execution or session.
    Interrupted,
}

/// Presentation-agnostic classification of one inbound RAEP frame.
pub enum DeliveryItem {
    /// A sequenced event requiring explicit post-application confirmation.
    Event(Box<EventDelivery>),
    /// An unsequenced correlated response envelope (never requires confirmation).
    Response {
        /// Request identifier this response answers.
        request: FrameId,
        /// Decoded response envelope.
        envelope: Box<Envelope<Response>>,
    },
    /// A connection-level control frame (for example a heartbeat).
    Control(Box<Envelope<Control>>),
    /// A recovery condition requiring consumer inspection or reattachment.
    Recovery(DeliveryRecovery),
}
