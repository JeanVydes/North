//! Detach revokes the binding before the WebSocket writer retires its reader.

use north_domain::{
    AttachmentId, Control, DeliveryInterrupted, ErrorCode, ProtocolError, StandardErrorCode,
};
use raep_client::Delivery;

// A pending read may lose authority before the correlated Detached reply.
// This notice never completes Detach. RAEP rejects repeated interruptions,
// stream changes and out-of-order events before handing frames to the test.
pub(super) fn reader_revoked(
    expected: &AttachmentId,
    control: &Control,
    delivery: &Delivery,
) -> bool {
    matches!(control, Control::DeliveryInterrupted(notice)
        if notice.attachment == *expected
            && notice.error.code == ErrorCode::Standard(StandardErrorCode::Forbidden)
            && notice.error.replay_gap.is_none()
            && *delivery == Delivery::Interrupted)
}

#[test]
fn only_the_detaching_readers_revocation_can_precede_the_reply() {
    let expected = AttachmentId::generate();
    let notice = |code| {
        Control::DeliveryInterrupted(DeliveryInterrupted {
            attachment: expected.clone(),
            error: ProtocolError::new(ErrorCode::Standard(code), "reader interrupted"),
        })
    };
    let revoked = notice(StandardErrorCode::Forbidden);
    assert!(reader_revoked(&expected, &revoked, &Delivery::Interrupted));
    assert!(!reader_revoked(
        &AttachmentId::generate(),
        &revoked,
        &Delivery::Interrupted
    ));
    assert!(!reader_revoked(
        &expected,
        &notice(StandardErrorCode::BackendFailure),
        &Delivery::Interrupted
    ));
    assert!(!reader_revoked(
        &expected,
        &revoked,
        &Delivery::ReplayExpired { resume_from: 1 }
    ));
}
