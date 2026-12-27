//! CLI resource selector parsing.

use super::{Error, ResourceSpec};
use north_domain::{
    AgentId, ExecutionId, ExtensionName, ExtensionResourceRef, MessageId, ResourceId,
};
use std::str::FromStr;

pub(super) fn resource_spec(raw: &str) -> Result<ResourceSpec, Error> {
    if raw == "session" {
        return Ok(ResourceSpec::Session);
    }
    if raw == "server" {
        return Ok(ResourceSpec::Server);
    }
    if let Some(id) = raw.strip_prefix("agent:") {
        return Ok(ResourceSpec::Agent(
            AgentId::from_str(id).map_err(|_| Error::Arguments)?,
        ));
    }
    if let Some(id) = raw.strip_prefix("execution:") {
        return Ok(ResourceSpec::Execution(
            ExecutionId::from_str(id).map_err(|_| Error::Arguments)?,
        ));
    }
    if let Some(id) = raw.strip_prefix("message:") {
        return Ok(ResourceSpec::Message(
            MessageId::from_str(id).map_err(|_| Error::Arguments)?,
        ));
    }
    if let Some(rest) = raw.strip_prefix("extension:") {
        let (kind, id) = rest.split_once(':').ok_or(Error::Arguments)?;
        return Ok(ResourceSpec::Extension(ExtensionResourceRef {
            kind: ExtensionName::from_str(kind).map_err(|_| Error::Arguments)?,
            id: ResourceId::from_str(id).map_err(|_| Error::Arguments)?,
        }));
    }
    Err(Error::Arguments)
}
