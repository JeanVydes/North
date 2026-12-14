//! One authorized discovery snapshot, not a grant or a request to attach.
use crate::printable::LIMIT;
use crate::{Error, exchange};
use raep_net::{Endpoint, Limits};
use raep_types::{CapabilitySet, DiscoveryResult};
use serde::Serialize;

#[derive(Serialize)]
pub(super) struct Report {
    // The intersection for this core-only client offer, not server inventory.
    negotiated: CapabilitySet,
    discovery: DiscoveryResult,
}

pub(super) async fn fetch(endpoint: Endpoint) -> Result<Report, Error> {
    let endpoint = endpoint.with_limits(Limits {
        frame_bytes: LIMIT,
        ..Limits::default()
    })?;
    let mut client = exchange::connect(endpoint.websocket().await?).await?;
    let result = exchange::discover(&mut client).await;
    let closed = client.shutdown().await;
    let discovery = result?;
    closed.map_err(exchange::Error::Shutdown)?;
    Ok(Report {
        negotiated: client.handshake().welcome.capabilities.clone(),
        discovery,
    })
}

#[cfg(test)]
mod tests {
    use super::{LIMIT, Report};
    use raep_types::{
        AgentDescriptor, AgentId, CapabilitySet, DiscoveryResult, StandardCapability,
    };

    fn report(name: String) -> Result<Report, raep_types::IdentifierError> {
        let mut negotiated = CapabilitySet::new();
        negotiated.insert(StandardCapability::Presentation);
        Ok(Report {
            negotiated,
            discovery: DiscoveryResult {
                agents: vec![AgentDescriptor {
                    id: AgentId::new("example")?,
                    name,
                    description: None,
                    resources: vec![],
                }],
                operations: vec![],
            },
        })
    }

    #[test]
    fn terminal_escapes_are_lossless_json() -> Result<(), Box<dyn std::error::Error>> {
        #[derive(serde::Deserialize)]
        struct Decoded {
            negotiated: CapabilitySet,
            discovery: DiscoveryResult,
        }
        let report = report("ç🌐\u{1b}[31m\n\t\u{7f}\u{9b}\u{202e}\\\"".repeat(8192))?;
        let mut output = vec![];
        crate::printable::write(&report, &mut output)?;
        let json = output.strip_suffix(b"\n").ok_or("missing newline")?;
        assert!(json.iter().all(|byte| (b' '..=b'~').contains(byte)));
        let decoded: Decoded = serde_json::from_slice(json)?;
        assert_eq!(decoded.discovery, report.discovery);
        assert_eq!(decoded.negotiated, report.negotiated);
        Ok(())
    }

    #[test]
    fn expansion_does_not_publish_a_partial_document() -> Result<(), Box<dyn std::error::Error>> {
        let report = report("\u{7f}".repeat(LIMIT / 6))?;
        let mut output = vec![];
        assert!(crate::printable::write(&report, &mut output).is_err());
        assert_eq!(output.len(), 0);
        Ok(())
    }
}
