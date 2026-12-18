//! Same RAEP session, two bindings selected per execution. Proves host-side
//! selection on one session through the real RAEP client and real daemon.
#![cfg(all(target_os = "linux", feature = "stock-sqlite"))]
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines,
    clippy::disallowed_types,
    reason = "integration test harness"
)]

#[path = "startup/mod.rs"]
mod startup;

use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
use raep_types::{
    AdvertisedCapability, AttachAccess, AttachRequest, ClientId, Content, ContentPart, Event,
    ExecutionAccepted, ExecutionLifecycle, ExecutionOutcome, ExtensionContent, ExtensionName,
    Frame, FrameId, InvocationId, Message, MessageId, Negotiate, Request, Response, SessionTarget,
    SubmitRequest,
};
use std::{
    error::Error,
    fs,
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
};

type R<T = ()> = Result<T, Box<dyn Error>>;

async fn mock_provider() -> R<(SocketAddr, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let calls = Arc::new(AtomicUsize::new(0));
    let models = Arc::new(Mutex::new(Vec::new()));
    let calls_s = calls.clone();
    let models_s = models.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                break;
            };
            let calls = calls_s.clone();
            let models = models_s.clone();
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    req.extend_from_slice(&buf[..n]);
                    if req.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&req).to_string();
                let len: usize = text
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().ok())?
                    })
                    .unwrap_or(0);
                let head = req
                    .windows(4)
                    .position(|w| w == b"\r\n\r\n")
                    .map_or(req.len(), |p| p + 4);
                while req.len() < head + len {
                    let Ok(n) = s.read(&mut buf).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    req.extend_from_slice(&buf[..n]);
                }
                let body = serde_json::from_slice::<serde_json::Value>(
                    &req[head..head + len.min(req.len() - head)],
                )
                .unwrap_or_default();
                let model = body["model"].as_str().unwrap_or("unknown").to_owned();
                calls.fetch_add(1, Ordering::Relaxed);
                models.lock().await.push(model.clone());
                let sse = format!(
                    "data: {{\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"hi {model}\"}}}}]}}\n\n\
                     data: {{\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}],\"usage\":{{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}}}\n\n\
                     data: [DONE]\n\n"
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{sse}",
                    sse.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            });
        }
    });
    Ok((addr, calls, models))
}

fn private_dir() -> R<(tempfile::TempDir, std::path::PathBuf)> {
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(std::env::var_os("HOME").ok_or("HOME")?)?;
    let dir = temp.path().canonicalize()?;
    Ok((temp, dir))
}

fn locked_registry() -> R<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Meta {
        packages: Vec<Pkg>,
    }
    #[derive(serde::Deserialize)]
    struct Pkg {
        name: String,
        manifest_path: std::path::PathBuf,
    }
    let host = String::from_utf8(Command::new("rustc").arg("-vV").output()?.stdout)?
        .lines()
        .find_map(|l| l.strip_prefix("host: "))
        .ok_or("host")?
        .to_owned();
    let out = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--frozen",
            "--filter-platform",
            &host,
        ])
        .output()?;
    if !out.status.success() {
        return Err("metadata".into());
    }
    let meta: Meta = serde_json::from_slice(&out.stdout)?;
    let pkg = meta
        .packages
        .into_iter()
        .find(|p| p.name == "icr")
        .ok_or("icr")?;
    let path = pkg
        .manifest_path
        .ancestors()
        .nth(3)
        .ok_or("icr layout")?
        .join("registry");
    let data = icr::Registry::load(&path)?;
    let digest = icr::publication::generate(
        &data,
        icr::ledger::RegistrySchemaVersion::new(icr::ledger::RegistrySchemaVersion::CURRENT)?,
        None,
    )?
    .manifest
    .dataset_digest;
    Ok((
        serde_json::to_string(&path)?,
        serde_json::to_string(&digest)?,
    ))
}

async fn connect(endpoint: &Endpoint) -> R<Client<NetworkCarrier>> {
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: vec![AdvertisedCapability::Extension(ExtensionName::new(
            north_selection::EXTENSION,
        )?)],
    };
    Ok(Client::connect(endpoint.websocket().await?, offer, 16).await?)
}

async fn exchange(client: &mut Client<NetworkCarrier>, request: Request) -> R<Response> {
    let id = client
        .send(raep_types::Envelope::new(
            FrameId::generate(),
            0,
            (),
            request,
        ))
        .await?;
    let frame = client.receive().await?.ok_or("no reply")?.frame;
    let Frame::Response(response) = frame else {
        return Err("not response".into());
    };
    assert_eq!(id, response.header.metadata.request);
    Ok(response.message)
}

async fn submit_and_collect(
    client: &mut Client<NetworkCarrier>,
    attachment: &raep_types::Attachment,
    binding: Option<&str>,
    text: &str,
) -> R<ExecutionOutcome> {
    let mut parts = vec![ContentPart::Text(text.into())];
    if let Some(alias) = binding {
        let encoded = serde_json::to_string(&north_selection::Selection {
            binding: alias.to_owned(),
        })?;
        let payload: serde_json::Value = serde_json::from_str(&encoded)?;
        parts.push(ContentPart::Extension(ExtensionContent {
            name: ExtensionName::new(north_selection::EXTENSION)?,
            payload,
        }));
    }
    let req = SubmitRequest {
        attachment: attachment.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(parts)?,
        },
    };
    let corr = client
        .send(raep_types::Envelope::new(
            FrameId::generate(),
            0,
            (),
            Request::Submit(req),
        ))
        .await?;
    // read admission
    let execution;
    loop {
        let frame = client.receive().await?.ok_or("eof")?.frame;
        if let Frame::Response(r) = frame {
            assert_eq!(corr, r.header.metadata.request);
            match r.message {
                Response::Accepted(ExecutionAccepted { execution: e }) => {
                    execution = Some(e);
                    break;
                }
                Response::Rejected(err) => return Err(format!("rejected: {err:?}").into()),
                other => return Err(format!("unexpected: {other:?}").into()),
            }
        }
    }
    let execution = execution.ok_or("no execution")?;
    loop {
        let frame = client.receive().await?.ok_or("eof")?.frame;
        if let Frame::Event(ev) = frame
            && let Event::Execution(payload) = ev.message
            && payload.execution_id == execution
            && let raep_types::ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome,
            }) = payload.observation
        {
            return match outcome {
                ExecutionOutcome::Completed { .. } => Ok(outcome),
                other => Err(format!("unexpected outcome: {other:?}").into()),
            };
        }
    }
}

fn write_config(
    dir: &std::path::Path,
    reg: &str,
    digest: &str,
    provider_addr: SocketAddr,
) -> R<std::path::PathBuf> {
    let config = dir.join("config.toml");
    fs::write(
        &config,
        format!(
            r#"
[daemon]
listen = "127.0.0.1:0"
principal = "test-owner"
scope = "test"
[daemon.text]
binding = "a"
[daemon.text.descriptor]
id = "north"
name = "North"
description = "Single text inference"
resources = []
[supervisor]
parallelism = 1
recovery_bound = 8
[provider]
registry = {{ path = {reg}, digest = {digest} }}
activation_limit = 4
[provider.deployments.upstream]
service = "https://api.openai.com/v1"
proxy = "http://{provider_addr}/v1"
authority = "local-ci"
authentication = {{ scheme = "bearer" }}
credential_env = "OPENAI_API_KEY"
[provider.bindings.a]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "upstream"
conditions = {{ execution = [{{ mode = "stream" }}], validity = {{ start = "2020-01-01T00:00:00Z", end = "2030-01-01T00:00:00Z" }} }}
[provider.bindings.b]
offering = "openai/gpt-6.2-astra"
surface = "openai/chat-completions"
deployment = "upstream"
conditions = {{ execution = [{{ mode = "stream" }}], validity = {{ start = "2020-01-01T00:00:00Z", end = "2030-01-01T00:00:00Z" }} }}
"#
        ),
    )?;
    Ok(config)
}

#[tokio::test]
async fn one_session_two_bindings_and_unknown_rejected_before_provider() -> R {
    let (provider_addr, calls, models) = mock_provider().await?;
    let (_tmp, dir) = private_dir()?;
    let (reg, digest) = locked_registry()?;
    let config = write_config(&dir, &reg, &digest, provider_addr)?;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_northd"));
    cmd.arg("--config")
        .arg(&config)
        .env("OPENAI_API_KEY", "test-key")
        .env(
            "NORTH_DAEMON_TOKEN",
            "north-fixture-only-control-secret-00001",
        );
    let (mut daemon, first) = startup::launch(&mut cmd)?;
    let line = first.lines().next().ok_or("no endpoint")?.to_string();
    let addr = line
        .split("http://")
        .nth(1)
        .ok_or_else(|| format!("no addr in '{line}'"))?
        .trim();
    let endpoint: SocketAddr = addr
        .parse()
        .map_err(|e| format!("endpoint parse '{addr}': {e}"))?;
    let endpoint = Endpoint::new(
        &format!("http://{endpoint}/"),
        "north-fixture-only-control-secret-00001",
    )?;

    let mut client = connect(&endpoint).await?;
    let Response::Discovery(catalog) = exchange(
        &mut client,
        Request::Discover(raep_types::DiscoverRequest {}),
    )
    .await?
    else {
        return Err("no discovery".into());
    };
    let [agent] = catalog.agents.as_slice() else {
        return Err("expected one agent".into());
    };
    let attachment = match exchange(
        &mut client,
        Request::Attach(AttachRequest {
            target: SessionTarget::Create(agent.id.clone()),
            access: AttachAccess::AcquireController,
            invocation: InvocationId::generate(),
            after: None,
        }),
    )
    .await?
    {
        Response::Attached(a) => a,
        other => return Err(format!("attach: {other:?}").into()),
    };

    let out_a = submit_and_collect(&mut client, &attachment, Some("a"), "hello").await?;
    assert!(matches!(out_a, ExecutionOutcome::Completed { .. }));
    let out_b = submit_and_collect(&mut client, &attachment, Some("b"), "hello").await?;
    assert!(matches!(out_b, ExecutionOutcome::Completed { .. }));
    assert_eq!(
        models.lock().await.clone(),
        vec!["gpt-6.3-astra".to_owned(), "gpt-6.2-astra".to_owned()]
    );
    assert_eq!(calls.load(Ordering::Relaxed), 2);

    let err = submit_and_collect(&mut client, &attachment, Some("missing"), "hello")
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("rejected")
            || err.contains("Rejected")
            || err.contains("unknown")
            || err.contains("binding")
    );
    assert_eq!(
        calls.load(Ordering::Relaxed),
        2,
        "unknown alias must not contact provider"
    );

    client.shutdown().await?;
    daemon.0.kill().ok();
    let _ = daemon.0.wait();
    Ok(())
}
