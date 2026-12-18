use super::support::R;
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
use raep_types::{
    AdvertisedCapability, ClientId, Content, ContentPart, Event, ExecutionAccepted,
    ExecutionLifecycle, ExecutionOutcome, ExtensionContent, ExtensionName, Frame, FrameId,
    InvocationId, Message, MessageId, Negotiate, Request, Response, SubmitRequest,
};
use std::{fs, net::SocketAddr, os::unix::fs::PermissionsExt, process::Command};
pub(super) fn private_dir() -> R<(tempfile::TempDir, std::path::PathBuf)> {
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(std::env::var_os("HOME").ok_or("HOME")?)?;
    let dir = temp.path().canonicalize()?;
    Ok((temp, dir))
}

pub(super) fn locked_registry() -> R<(String, String)> {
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

pub(super) async fn connect(endpoint: &Endpoint) -> R<Client<NetworkCarrier>> {
    let offer = Negotiate {
        client: ClientId::generate(),
        capabilities: vec![AdvertisedCapability::Extension(ExtensionName::new(
            north_selection::EXTENSION,
        )?)],
    };
    Ok(Client::connect(endpoint.websocket().await?, offer, 16).await?)
}

pub(super) async fn exchange(client: &mut Client<NetworkCarrier>, request: Request) -> R<Response> {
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

pub(super) async fn submit_and_collect(
    client: &mut Client<NetworkCarrier>,
    attachment: &raep_types::Attachment,
    binding: Option<&str>,
    text: &str,
) -> R<ExecutionOutcome> {
    let mut parts = vec![ContentPart::Text(text.into())];
    if let Some(alias) = binding {
        let alias: north_selection::BindingAlias = alias.parse()?;
        let encoded = serde_json::to_string(&north_selection::Selection { binding: alias })?;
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

pub(super) fn write_config(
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
