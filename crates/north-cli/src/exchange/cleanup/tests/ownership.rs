//! Close is scoped to the exact correlated disposable attachment.
#[allow(
    clippy::wildcard_imports,
    reason = "test module uses the fixture prelude"
)]
use super::*;

#[tokio::test]
async fn close_requires_the_correlated_create_and_exact_current_pair()
-> Result<(), Error<io::Error>> {
    let carrier = peer(Fault::WrongAttach);
    let calls = Arc::clone(&carrier.calls);
    let exchange = execute(
        carrier,
        CommandKind::Prompt {
            text: "task".into(),
            binding: None,
        },
        &mut Vec::new(),
    )
    .await?;
    assert!(exchange.owned.is_none());
    let (result, _) = exchange.finish(deadline()).await;
    assert!(result.is_err());
    assert_eq!(calls.snapshot(), [0, 0, 1, 0]);

    for session_changed in [true, false] {
        let carrier = peer(Fault::Cancelled);
        let calls = Arc::clone(&carrier.calls);
        let mut exchange = execute(
            carrier,
            CommandKind::Prompt {
                text: "task".into(),
                binding: None,
            },
            &mut Vec::new(),
        )
        .await?;
        let mut mismatch = exchange.client.attachment().ok_or(Error::Binding)?.clone();
        if session_changed {
            mismatch.session = SessionId::generate();
        } else {
            mismatch.attachment = AttachmentId::generate();
        }
        exchange.owned = Some(OwnedSession::created(&mismatch));
        let (_, report) = exchange.finish(deadline()).await;
        assert_eq!(report.close, Some(Cause::Protocol));
        assert_eq!(calls.snapshot(), [0, 0, 1, 1]);
    }
    Ok(())
}
