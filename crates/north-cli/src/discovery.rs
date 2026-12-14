//! One authorized discovery snapshot, not a grant or a request to attach.
use crate::{Error, exchange};
use raep_net::{Endpoint, Limits};
use raep_types::{CapabilitySet, DiscoveryResult};
use serde::Serialize;
use std::io::{self, Write};

// Cap both a single received frame and the entire printable report, including LF.
const LIMIT: usize = 4 * 1024 * 1024;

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

impl Report {
    /// Serialize the upstream descriptors as-is. No schema traversal or
    /// interpretation by the CLI. A size or codec error emits nothing.
    pub(super) fn write(&self, mut output: impl Write) -> io::Result<()> {
        let mut buffer = Buffer(Vec::new());
        self.serialize(&mut serde_json::Serializer::with_formatter(
            &mut buffer,
            Printable,
        ))
        .map_err(io::Error::other)?;
        buffer.write_all(b"\n")?;
        output.write_all(&buffer.0)?;
        output.flush()
    }
}

struct Buffer(Vec<u8>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self
            .0
            .len()
            .checked_add(bytes.len())
            .is_none_or(|size| size > LIMIT)
        {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "discovery output exceeded limit",
            ));
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Serde escapes quotes, backslashes and C0. Escape all remaining non-printable
/// and non-ASCII text as JSON UTF-16 units, including DEL, C1 and bidi controls.
struct Printable;

impl serde_json::ser::Formatter for Printable {
    fn write_string_fragment<W: Write + ?Sized>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        for unit in fragment.encode_utf16() {
            match u8::try_from(unit) {
                Ok(byte @ b' '..=b'~') => writer.write_all(&[byte])?,
                _ => write!(writer, r"\u{unit:04x}")?,
            }
        }
        Ok(())
    }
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
        report.write(&mut output)?;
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
        assert!(report.write(&mut output).is_err());
        assert_eq!(output.len(), 0);
        Ok(())
    }
}
