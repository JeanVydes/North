use super::*;

async fn exchange(client: &mut Client<NetworkCarrier>, request: Request) -> Check<Response> {
    let id = client
        .send(Envelope::new(FrameId::generate(), 0, (), request))
        .await?;
    let Frame::Response(response) = client.receive().await?.ok_or("no response")?.frame else {
        return Err("not a response".into());
    };
    assert_eq!(response.header.metadata.request, id);
    Ok(response.message)
}

async fn connect(
    origin: &str,
    credential: &str,
    session: Option<raep_types::SessionId>,
) -> Check<(Client<NetworkCarrier>, Attachment)> {
    let carrier = Endpoint::new(origin, credential)?.websocket().await?;
    let mut client = Client::connect(
        carrier,
        Negotiate {
            client: ClientId::generate(),
            capabilities: vec![],
        },
        8,
    )
    .await?;
    let (target, access) = match session {
        Some(id) => (SessionTarget::Existing(id), AttachAccess::Observe),
        None => (
            SessionTarget::Create(AgentId::new("demo")?),
            AttachAccess::AcquireController,
        ),
    };
    let request = Request::Attach(AttachRequest {
        target,
        access,
        invocation: InvocationId::generate(),
        after: None,
    });
    let Response::Attached(binding) = exchange(&mut client, request).await? else {
        return Err("attachment failed".into());
    };
    Ok((client, binding))
}

async fn call(
    client: &mut Client<NetworkCarrier>,
    a: &Attachment,
    name: &str,
    input: &str,
) -> Check<Response> {
    exchange(
        client,
        Request::Invoke(InvokeRequest {
            attachment: a.attachment.clone(),
            invocation: InvocationId::generate(),
            contract: contract(name)?,
            resource: ResourceRef::Session(a.session.clone()),
            input: input.into(),
        }),
    )
    .await
}

fn returned(response: Response) -> Check<String> {
    let Response::Invoked(InvocationOutcome::Returned(text)) = response else {
        return Err(format!("unexpected response: {response:?}").into());
    };
    Ok(text.as_str().ok_or("not a string")?.to_owned())
}

#[tokio::test]
async fn retained_behavior_survives_websocket_disconnect() -> Check {
    tokio::time::timeout(Duration::from_secs(10), exercise()).await?
}

async fn exercise() -> Check {
    let (who, model, polls) = fixture()?;
    let stop = CancellationToken::new();
    let (runtime, worker) =
        Supervisor::start(Memory::new(), model, &who, ONE, ONE, stop.clone()).await?;
    let runs = Arc::new(AtomicUsize::new(0));
    let reads = Arc::new(AtomicUsize::new(0));
    let denies = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let mut ops = OperationRegistry::new(2, 16384, 16384);
    ops.register(Operation(
        contract(START)?,
        Start {
            runtime: runtime.clone(),
            runs: runs.clone(),
            entered: entered.clone(),
            release: release.clone(),
        },
    ))?;
    ops.register(Operation(
        contract(READ)?,
        Inspect {
            reader: runtime.observations(),
            calls: reads.clone(),
        },
    ))?;
    let server = ProtocolServer::with_runtime(
        ServerConfig::default(),
        ReferenceRuntime::new().bind_operations(ops),
    )?;
    let app = raep_http::router(raep_http::shared_state(
        server,
        Access(denies.clone()),
        Access(denies.clone()),
        4,
    )?);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let serving = tokio::spawn(async move { axum::serve(listener, app).await });
    let (mut first, a) = connect(&origin, "owner-token", None).await?;
    let id = returned(call(&mut first, &a, START, "run").await?)?;
    entered.notified().await;
    // The pinned network carrier waits for peer Close or EOF. Work stays
    // suspended until a new observer confirms the committed Start.
    first.shutdown().await?;
    let (mut fresh, b) = connect(&origin, "owner-token", Some(a.session)).await?;
    assert_ne!(a.attachment, b.attachment);
    assert_eq!(returned(call(&mut fresh, &b, READ, &id).await?)?, "started");
    release.notify_one();
    assert_eq!(
        terminal(
            &runtime.observations(),
            &who,
            &ExecutionId::new(id.clone())?
        )
        .await?,
        Outcome::Completed
    );
    assert_eq!(
        returned(call(&mut fresh, &b, READ, &id).await?)?,
        "completed:42"
    );
    fresh.shutdown().await?;
    // Give another authenticated principal its own valid attachment and
    // the exact execution ID. The operation grant must fail before dispatch.
    let (mut outsider, c) = connect(&origin, "other-token", None).await?;
    assert!(matches!(
        call(&mut outsider, &c, READ, &id).await?,
        Response::Rejected(error) if error.code == ErrorCode::Standard(StandardErrorCode::Forbidden)
    ));
    outsider.shutdown().await?;
    serving.abort();
    stop.cancel();
    worker.await??;
    assert_eq!(denies.load(Ordering::SeqCst), 1);
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(polls.load(Ordering::SeqCst), 0);
    Ok(())
}
