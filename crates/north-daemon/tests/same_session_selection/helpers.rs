use super::support::R;
use norte_core::{Message, Part, Role, TextPart};
use north_domain::{
    AdvertisedCapability, Attachment, ClientId, Domain, Event, ExecutionAccepted,
    ExecutionLifecycle, ExecutionOutcome, ExtensionName, Frame, FrameId, InvocationId, Negotiate,
    NorthDomain, Request, Response, SubmitRequest,
};
use raep_client::Client;
use raep_net::{Endpoint, NetworkCarrier};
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

pub(super) async fn connect(
    endpoint: &Endpoint,
) -> R<Client<NorthDomain, NetworkCarrier<NorthDomain>>> {
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: NorthDomain::identity()?,
        capabilities: vec![AdvertisedCapability::Extension(ExtensionName::new(
            north_selection::EXTENSION,
        )?)],
    };
    Ok(Client::connect(endpoint.websocket::<NorthDomain>().await?, offer, 16).await?)
}

pub(super) async fn exchange(
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    request: Request,
) -> R<Response> {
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
    client: &mut Client<NorthDomain, NetworkCarrier<NorthDomain>>,
    attachment: &Attachment,
    binding: Option<&str>,
    text: &str,
) -> R<ExecutionOutcome> {
    let mut parts = vec![Part::Text(TextPart::new(text))];
    if let Some(alias) = binding {
        let alias: north_selection::BindingAlias = alias.parse()?;
        let selection = north_selection::Selection { binding: alias };
        let content = selection.extension_content()?;
        parts.push(Part::Extension(norte_core::ExtensionPart {
            namespace: content.name.to_string(),
            data: content.payload,
        }));
    }
    let req = SubmitRequest {
        attachment: attachment.attachment.clone(),
        invocation: InvocationId::generate(),
        message: Message::new(Role::User, parts),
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
        let processed = client.receive().await?.ok_or("eof")?;
        let frame = processed.frame.clone();
        let delivered_event = matches!(processed.delivery, raep_client::Delivery::Deliver { .. })
            && matches!(&frame, Frame::Event(_));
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
        // Confirm delivered events after inspection; this consumes progress
        // observations that are irrelevant to this witness without falsifying
        // delivery semantics.
        if delivered_event {
            client.confirm_processed(&processed)?;
        }
    }
    let execution = execution.ok_or("no execution")?;
    loop {
        let processed = client.receive().await?.ok_or("eof")?;
        let frame = processed.frame.clone();
        let delivered_event = matches!(processed.delivery, raep_client::Delivery::Deliver { .. })
            && matches!(&frame, Frame::Event(_));
        let settled = if let Frame::Event(ev) = &frame
            && let Event::Execution(payload) = &ev.message
            && payload.execution_id == execution
            && let raep_types::ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome,
            }) = &payload.observation
        {
            Some(outcome.clone())
        } else {
            None
        };
        if delivered_event {
            client.confirm_processed(&processed)?;
        }
        if let Some(outcome) = settled {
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
    expiry: &str,
) -> R<std::path::PathBuf> {
    let agents_directory = dir.join("agents-tree");
    fs::create_dir_all(agents_directory.join("agents"))?;
    fs::write(
        agents_directory.join("config.toml"),
        "default = \"north\"\n",
    )?;
    fs::write(
        agents_directory.join("agents/north.toml"),
        "id = \"north\"\nname = \"North\"\n[instructions]\ntext = \"fixture\"\n",
    )?;
    let agents = serde_json::to_string(&agents_directory)?;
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
[agents]
directory = {agents}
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
[provider.bindings.a.declared.quirks]
categories = [{{ category = "no_stream_usage", value = "no_stream_usage" }}]
[provider.bindings.b]
offering = "openai/gpt-6.2-astra"
surface = "openai/chat-completions"
deployment = "upstream"
conditions = {{ execution = [{{ mode = "stream" }}], validity = {{ start = "2020-01-01T00:00:00Z", end = "{expiry}" }} }}
[provider.bindings.b.declared.quirks]
replace = []
"#
        ),
    )?;
    Ok(config)
}
