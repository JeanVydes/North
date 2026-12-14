//! Read-only readiness for a single local boot. Never uses the owner's token.
use crate::{exchange, local_instance::Observation, local_service};
use raep_net::{Endpoint, NetworkError};
use raep_types::StandardErrorCode;
use std::{path::PathBuf, time::Duration};
use tokio::{task, time};

const DEADLINE: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("local service probe timed out")]
    Deadline,
    #[error("local service locator worker failed")]
    Worker(#[from] task::JoinError),
    #[error("local service inactive")]
    Inactive,
    #[error("invalid local service locator")]
    Invalid,
    #[error("local service instance changed")]
    Changed,
    #[error("local service locator unavailable")]
    Unavailable(#[source] std::io::Error),
    #[error("local service authentication denied")]
    Denied,
    #[error("wrong local service application or boot")]
    WrongInstance,
    #[error("local service connection failed")]
    Connection(#[source] NetworkError),
    #[error("local service protocol failure")]
    Protocol(#[source] exchange::Error<NetworkError>),
    #[error("invalid local service discovery")]
    Discovery,
}

impl From<local_service::Error> for Error {
    fn from(error: local_service::Error) -> Self {
        match error {
            local_service::Error::Inactive => Self::Inactive,
            local_service::Error::Invalid => Self::Invalid,
            local_service::Error::Changed => Self::Changed,
            local_service::Error::Io(source) => Self::Unavailable(source),
        }
    }
}

impl From<NetworkError> for Error {
    fn from(error: NetworkError) -> Self {
        match error {
            NetworkError::Status(401 | 403) => Self::Denied,
            NetworkError::Deadline => Self::Deadline,
            other => Self::Connection(other),
        }
    }
}

impl From<exchange::Error<NetworkError>> for Error {
    fn from(error: exchange::Error<NetworkError>) -> Self {
        match error {
            exchange::Error::Rejected(
                StandardErrorCode::Unauthorized | StandardErrorCode::Forbidden,
            ) => Self::Denied,
            other => Self::Protocol(other),
        }
    }
}

pub(super) async fn status(path: PathBuf) -> Result<(), Error> {
    time::timeout(DEADLINE, observe(path))
        .await
        .map_err(|_| Error::Deadline)?
}

async fn observe(path: PathBuf) -> Result<(), Error> {
    // Opening already rechecks the snapshot before returning the pinned descriptors.
    let snapshot = task::spawn_blocking(move || Observation::open(&path)).await??;
    let result = probe(snapshot.locator()).await;
    task::spawn_blocking(move || snapshot.recheck()).await??;
    result
}

async fn probe(locator: &local_service::Locator) -> Result<(), Error> {
    let token: &local_service::DiscoveryToken = locator.token();
    let boot: &local_service::BootId = locator.boot();
    let endpoint = Endpoint::new(&format!("http://{}", locator.address()), token.as_str())?
        .with_limits(raep_net::Limits {
            frame_bytes: 64 * 1024,
            ..Default::default()
        })?;
    let mut client = exchange::connect(endpoint.websocket().await?).await?;
    let result = if client.handshake().hello.server_version == boot.server_version() {
        exchange::discover(&mut client)
            .await
            .map_err(Error::from)
            .and_then(|catalog| validate(&catalog))
    } else {
        Err(Error::WrongInstance)
    };
    let closed = client.shutdown().await;
    result?;
    closed.map_err(exchange::Error::Shutdown)?;
    Ok(())
}

fn validate(catalog: &raep_types::DiscoveryResult) -> Result<(), Error> {
    match catalog.agents.as_slice() {
        [agent] if agent.id.as_str() == "north" => {
            if catalog.operations.is_empty() && agent.resources.is_empty() {
                Ok(())
            } else {
                Err(Error::Discovery)
            }
        }
        _ => Err(Error::WrongInstance),
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, validate};
    use raep_types::{AgentDescriptor, AgentId, DiscoveryResult, ResourceRef};

    #[test]
    fn require_exact_public_agent_and_no_authorized_resources()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut catalog = DiscoveryResult {
            agents: vec![],
            operations: vec![],
        };
        assert!(matches!(validate(&catalog), Err(Error::WrongInstance)));
        let mut agent = AgentDescriptor {
            id: AgentId::new("other")?,
            name: "North".into(),
            description: None,
            resources: vec![],
        };
        catalog.agents.push(agent.clone());
        assert!(matches!(validate(&catalog), Err(Error::WrongInstance)));
        agent.id = AgentId::new("north")?;
        catalog.agents = vec![agent.clone()];
        validate(&catalog)?;
        catalog.agents.push(agent.clone());
        assert!(matches!(validate(&catalog), Err(Error::WrongInstance)));
        agent.resources.push(ResourceRef::Server);
        catalog.agents = vec![agent];
        assert!(matches!(validate(&catalog), Err(Error::Discovery)));
        Ok(())
    }
}
