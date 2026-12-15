use super::*;

async fn exchange(client: &mut Client<NetworkCarrier>, request: Request) -> Check<Response> {
    let id = client
        .send(Envelope::new(FrameId::generate(), 0, (), request))
        .await?;
    let received = client.receive().await?.ok_or("no response")?.frame;
    let Frame::Response(response) = received else {
        return Err("not a response".into());
    };
    assert_eq!(response.header.metadata.request, id);
    Ok(response.message)
}

async fn connect(
    origin: &str,
    credential: &str,
    session: Option<(raep_types::SessionId, AttachAccess)>,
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
        Some((id, mode)) => (SessionTarget::Existing(id), mode),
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

fn forbidden(response: Response) -> Check {
    if !matches!(
        response,
        Response::Rejected(error) if error.code == ErrorCode::Standard(StandardErrorCode::Forbidden)
    ) {
        return Err("expected forbidden".into());
    }
    Ok(())
}

async fn verify_catalog(first: &mut Client<NetworkCarrier>) -> Check {
    let Response::Discovery(catalog) =
        exchange(first, Request::Discover(raep_types::DiscoverRequest {})).await?
    else {
        return Err("no discovery".into());
    };
    assert_eq!(catalog.operations.len(), 3);
    for name in [READ, FINISH, START] {
        let exact = contract(name)?;
        assert!(catalog.operations.iter().any(|d| d.id == exact));
    }
    Ok(())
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
    let grants = Arc::new(Grants::granted());
    let factory = compose(&grants).ok_or("unresolved dependency")?;
    let refused = Arc::new(AtomicUsize::new(0));
    let mut ops = OperationRegistry::new(4, 16384, 16384);
    ops.register(Operation(contract(ADMIN)?, grants.clone()))?;
    ops.register(Operation(
        contract(START)?,
        Start {
            factory,
            refused: refused.clone(),
            runtime: runtime.clone(),
            runs: runs.clone(),
            entered: entered.clone(),
            release: release.clone(),
        },
    ))?;
    for name in [READ, FINISH] {
        let membership = runtime.clone();
        ops.register(Operation(
            contract(name)?,
            Inspect {
                member: Box::new(move |who, id, session| {
                    let membership = membership.clone();
                    Box::pin(async move {
                        matches!(
                            membership.belongs_to_session(&who, &id, &session).await,
                            Ok(true)
                        )
                    })
                }),
                reader: runtime.observations(),
                calls: reads.clone(),
            },
        ))?;
    }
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
    verify_catalog(&mut first).await?;
    // The fixture host provisions the same scope on both sides, not the consumer.
    runtime
        .create(
            &who,
            &RequestKey::new("session")?,
            &Fingerprint::new("create")?,
            &SessionId::new(a.session.as_str())?,
        )
        .await?;
    exercise_clients(&origin, first, a, &entered, &release, &runs, &refused).await?;
    serving.abort();
    stop.cancel();
    worker.await??;
    assert_eq!(denies.load(Ordering::SeqCst), 1);
    assert_eq!(reads.load(Ordering::SeqCst), 5);
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    assert_eq!(grants.calls(), 1);
    assert_eq!(polls.load(Ordering::SeqCst), 0);
    Ok(())
}

async fn exercise_clients(
    origin: &str,
    mut first: Client<NetworkCarrier>,
    a: Attachment,
    entered: &Notify,
    release: &Notify,
    runs: &AtomicUsize,
    refused: &AtomicUsize,
) -> Check {
    forbidden(call(&mut first, &a, ADMIN, "withdraw").await?)?;
    let id = returned(call(&mut first, &a, START, "run").await?)?;
    entered.notified().await;
    let original = a.session.clone();
    // The pinned network carrier waits for peer Close or EOF. Work stays
    // suspended until a new observer confirms the committed Start.
    first.shutdown().await?;
    let (mut fresh, b) = connect(
        origin,
        "owner-token",
        Some((a.session, AttachAccess::Observe)),
    )
    .await?;
    assert_ne!(a.attachment, b.attachment);
    assert_eq!(returned(call(&mut fresh, &b, READ, &id).await?)?, "started");
    forbidden(call(&mut fresh, &b, START, "run").await?)?;
    release.notify_one();
    assert_eq!(
        returned(call(&mut fresh, &b, FINISH, &id).await?)?,
        "completed:42"
    );
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(refused.load(Ordering::SeqCst), 0);
    fresh.shutdown().await?;
    // The same user on a different session cannot consume the retained result.
    let (mut sibling, unrelated) = connect(origin, "owner-token", None).await?;
    assert!(matches!(
        call(&mut sibling, &unrelated, FINISH, &id).await?,
        Response::Rejected(error) if error.code == ErrorCode::Standard(StandardErrorCode::NotFound)
    ));
    sibling.shutdown().await?;
    let (mut operator, control) = connect(origin, "operator-token", None).await?;
    assert_eq!(
        returned(call(&mut operator, &control, ADMIN, "withdraw").await?)?,
        "withdrawn"
    );
    operator.shutdown().await?;
    // A stays invocable. A second explicit request must reach the same
    // composition and fail at the withdrawn dependency, not at the caller.
    let (mut again, d) = connect(
        origin,
        "owner-token",
        Some((original, AttachAccess::AcquireController)),
    )
    .await?;
    let next = returned(call(&mut again, &d, START, "run").await?)?;
    assert_ne!(next, id);
    entered.notified().await;
    release.notify_one();
    assert_eq!(
        returned(call(&mut again, &d, FINISH, &next).await?)?,
        "indeterminate"
    );
    assert_eq!(refused.load(Ordering::SeqCst), 1);
    assert_eq!(
        returned(call(&mut again, &d, FINISH, &id).await?)?,
        "completed:42"
    );
    again.shutdown().await?;
    // Give another authenticated principal its own valid attachment and
    // the exact execution ID. The operation grant must fail before dispatch.
    let (mut outsider, c) = connect(origin, "other-token", None).await?;
    assert!(matches!(
        call(&mut outsider, &c, READ, &id).await?,
        Response::Rejected(error) if error.code == ErrorCode::Standard(StandardErrorCode::Forbidden)
    ));
    outsider.shutdown().await?;
    Ok(())
}
