//! Platform-independent `raep_client` delivery classification and error
//! recoverability policy for the browser boundary (`102-01`, `102-02`).

use raep_client::{ClientError, Delivery, NextError};

/// Exhaustive boundary disposition for one `raep_client::Delivery`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeliveryAction {
    /// Sequenced event requiring explicit FIFO confirmation after application.
    Deliver {
        /// Frame sequence number.
        sequence: u64,
    },
    /// Legitimately unsequenced frame carrying no confirmation token.
    Unsequenced,
    /// Duplicate, expired, or superseded-generation frame; ignore internally.
    Ignore,
    /// Sequence hole detected; caller must recover from `resume_from`.
    Gap {
        /// Last application-confirmed sequence.
        resume_from: u64,
        /// Sequence received out of order.
        next: u64,
    },
    /// Requested replay range expired; caller must rebuild from snapshot.
    ReplayExpired {
        /// Last application-confirmed sequence.
        resume_from: u64,
    },
    /// Stream interrupted without an explicit gap; caller must reattach.
    Interrupted,
}

/// Classifies every [`Delivery`] variant exhaustively so duplicates, expired
/// frames, and recovery states are never flattened into ordinary events.
#[must_use]
pub fn classify_delivery(delivery: &Delivery) -> DeliveryAction {
    match *delivery {
        Delivery::Deliver { sequence } => DeliveryAction::Deliver { sequence },
        Delivery::Unsequenced => DeliveryAction::Unsequenced,
        Delivery::Duplicate { .. }
        | Delivery::Expired { .. }
        | Delivery::StaleGeneration { .. } => DeliveryAction::Ignore,
        Delivery::Gap { resume_from, next } => DeliveryAction::Gap { resume_from, next },
        Delivery::ReplayExpired { resume_from } => DeliveryAction::ReplayExpired { resume_from },
        Delivery::Interrupted => DeliveryAction::Interrupted,
    }
}

/// Returns `true` when `error` leaves the RAEP client connected and able to
/// accept confirmations (specifically [`ClientError::ConfirmationBackpressure`]).
#[must_use]
pub fn is_recoverable_next_error<E: std::error::Error>(error: &NextError<E>) -> bool {
    matches!(
        error,
        NextError::Client(ClientError::ConfirmationBackpressure)
    )
}
