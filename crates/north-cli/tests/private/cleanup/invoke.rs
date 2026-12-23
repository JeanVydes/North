//! A delivered immediate result is never replayed when Close fails.
#[allow(
    clippy::wildcard_imports,
    reason = "test module uses the fixture prelude"
)]
use super::*;

#[tokio::test]
async fn close_failure_does_not_replay_or_invalidate_invoke()
-> Result<(), Box<dyn std::error::Error>> {
    let mut carrier = peer(Fault::Close);
    let calls = Arc::clone(&carrier.calls);
    let id = OperationContractId {
        name: "test.echo".parse()?,
        version: "1".parse()?,
    };
    carrier.operations.push(OperationDescriptor {
        id: id.clone(),
        title: "Return input".into(),
        description: None,
        scope: Scope::Extension(id.name.clone()),
        input_schema: true.into(),
        output_schema: true.into(),
        resources: vec![ResourceKind::Session],
        requires: CapabilitySet::new(),
        side_effect: SideEffect::Mutating,
        mode: InvocationMode::Immediate,
        idempotency: Idempotency::None,
    });
    let mut output = Vec::new();
    let command = CommandKind::Invoke(Box::new(crate::args::InvokeCommand {
        contract: id,
        input: "42".into(),
        resource: crate::args::ResourceSpec::Session,
        follow: false,
        after: None,
    }));
    let exchange = execute(carrier, command, &mut output).await?;
    assert_eq!(output, b"42\n");
    let (result, report) = exchange.finish(deadline()).await;
    result?;
    assert_eq!(report.close, Some(Cause::Transport));
    assert_eq!(calls.snapshot(), [0, 1, 1, 1]);
    Ok(())
}
