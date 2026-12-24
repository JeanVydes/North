//! Standard Agents configuration and discovery through the real daemon.
#![cfg(target_os = "linux")]

mod startup;

use north_domain::{
    AttachAccess, AttachRequest, ClientId, DiscoverRequest, Domain, Envelope, Frame, FrameId,
    InvocationId, Negotiate, NorthDomain, NorthSessionTarget, Request, Response, SessionTarget,
};
use raep_client::Client;
use raep_net::Endpoint;
use std::{
    error::Error,
    fs,
    net::SocketAddr,
    path::Path,
    process::Command,
    time::Duration,
};

type Check<T = ()> = Result<T, Box<dyn Error>>;
const TOKEN: &str = "north-fixture-only-agents-bearer-00001";

fn configure(path: &Path, listen: SocketAddr, agents: &Path) -> Check {
    let agents = serde_json::to_string(agents)?;
    fs::write(
        path,
        format!(
            r#"
[daemon]
listen = "{listen}"
principal = "fixture"
scope = "local"

[agents]
directory = {agents}

[supervisor]
parallelism = 1
recovery_bound = 1
"#
        ),
    )?;
    Ok(())
}

fn daemon(path: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_northd"));
    command
        .env_clear()
        .args(["--config"])
        .arg(path)
        .env("NORTH_DAEMON_TOKEN", TOKEN);
    command
}

#[tokio::test]
async fn configured_agent_is_discovered_and_session_created_without_text() -> Check {
    let directory = tempfile::tempdir()?;
    let agents = directory.path().join("agents-tree");
    fs::create_dir_all(agents.join("agents"))?;
    fs::write(agents.join("config.toml"), "default = \"build\"\n")?;
    fs::write(
        agents.join("agents/build.toml"),
        "id = \"build\"\nname = \"Build\"\ndescription = \"Builds things\"\n[instructions]\ntext = \"private instructions must never be discovered\"\n",
    )?;
    let config = directory.path().join("north.toml");
    configure(&config, "127.0.0.1:0".parse()?, &agents)?;
    let (_child, ready) = startup::launch(&mut daemon(&config))?;
    let origin = ready
        .trim()
        .strip_prefix("northd: ready ")
        .ok_or("missing ready")?;
    let endpoint = Endpoint::new(origin, TOKEN)?;
    let offer = Negotiate {
        client: ClientId::generate(),
        domain: NorthDomain::identity()?,
        capabilities: vec![],
    };
    let mut client = tokio::time::timeout(Duration::from_secs(5), async {
        let carrier = endpoint.websocket::<NorthDomain>().await?;
        Ok::<_, Box<dyn Error>>(Client::connect(carrier, offer, 4).await?)
    })
    .await??;
    let discovery_id = client
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            Request::Discover(DiscoverRequest {}),
        ))
        .await?;
    let Frame::Response(discovery) = client.receive().await?.ok_or("missing discovery")?.frame
    else {
        return Err("not a response".into());
    };
    assert_eq!(discovery.header.metadata.request, discovery_id);
    let wire = serde_json::to_string(&discovery.message)?;
    assert!(
        !wire.contains("private instructions"),
        "discovery leaked private instructions"
    );
    let Response::Discovery(catalog) = discovery.message else {
        return Err("missing discovery result".into());
    };
    let [agent] = catalog.agents.as_slice() else {
        return Err("expected exactly one configured agent".into());
    };
    assert_eq!(agent.agent.id.as_str(), "build");
    assert_eq!(agent.agent.name, "Build");
    assert_eq!(agent.agent.description.as_deref(), Some("Builds things"));
    let attach_id = client
        .send(Envelope::new(
            FrameId::generate(),
            0,
            (),
            Request::Attach(AttachRequest {
                after: None,
                target: SessionTarget::Create(NorthSessionTarget::Agent(
                    agent.agent.id.clone(),
                )),
                access: AttachAccess::AcquireController,
                invocation: InvocationId::generate(),
            }),
        ))
        .await?;
    let Frame::Response(attach) = client.receive().await?.ok_or("missing attach")?.frame else {
        return Err("not a response".into());
    };
    assert_eq!(attach.header.metadata.request, attach_id);
    assert!(matches!(attach.message, Response::Attached(_)));
    tokio::time::timeout(Duration::from_secs(5), client.shutdown()).await??;
    Ok(())
}
