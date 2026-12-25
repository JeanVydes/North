//! Stable RAEP request identity and its host binding.
use north_domain::NorthResource;
use north_operation_api::{InvocationContext, ResourceRef};
use north_runtime::{Fingerprint, RequestKey};
use raep_ports::RuntimeError;
use sha2::{Digest, Sha256};
use std::fmt::Write;

/// Frozen identity-scheme domain separator. The trailing `2` is the
/// version of North's request-identity scheme itself, deliberately
/// independent of the RAEP wire version: persisted request keys and
/// fingerprints in existing stores were derived with it, so renaming
/// it would silently re-key durable continuity after an upgrade.
const IDENTITY_SCHEME: &str = "north:raep:2";

// Host scopes keys by owner. Frame IDs, connection IDs and rotating credentials
// are not semantic identity. Lengths avoid ambiguity even for opaque Unicode IDs.
// `binding` exists only for inference submissions, where a deployment
// change must conflict on the same submit key; attach/create identities
// do not depend on any model binding.
pub(super) fn identity(
    ctx: &InvocationContext,
    binding: Option<&[u8; 32]>,
) -> Result<(RequestKey, Fingerprint), RuntimeError> {
    let extension_label;
    let (kind, resource) = match ctx.key().resource() {
        ResourceRef::Domain(NorthResource::Agent(id)) => {
            ("request.attach:create:agent", id.as_str())
        }
        ResourceRef::Server => ("request.attach:create:service", "server"),
        ResourceRef::Session(id) => ("request.submit:session", id.as_str()),
        ResourceRef::Extension(extension) => {
            extension_label = format!("{}:{}", extension.kind.as_str(), extension.id.as_str());
            ("request.attach:create:extension", extension_label.as_str())
        }
        _ => return Err(RuntimeError::InvalidIdentifier),
    };
    let mut digest = Sha256::new();
    for s in [IDENTITY_SCHEME, kind, resource, ctx.invocation().as_str()] {
        let len = u64::try_from(s.len()).map_err(|_| RuntimeError::InvalidIdentifier)?;
        digest.update(len.to_be_bytes());
        digest.update(s.as_bytes());
    }
    let request = RequestKey::new(format!("{:x}", digest.finalize()))
        .map_err(|_| RuntimeError::InvalidIdentifier)?;
    // A binding change must conflict on the *same* Submit key, not create
    // another intent. An Attach/Create is independent of provider selection.
    if matches!(ctx.key().resource(), ResourceRef::Session(_)) {
        let binding = binding.ok_or(RuntimeError::InvalidIdentifier)?;
        let digest = Sha256::new()
            .chain_update(b"north:submit:v1")
            .chain_update(binding)
            .chain_update(ctx.fingerprint().as_bytes())
            .finalize();
        return Ok((
            request,
            Fingerprint::new(format!("{digest:x}")).map_err(|_| RuntimeError::InvalidIdentifier)?,
        ));
    }
    let mut fingerprint = String::with_capacity(64);
    for byte in ctx.fingerprint().as_bytes() {
        write!(fingerprint, "{byte:02x}").map_err(|_| RuntimeError::InvalidIdentifier)?;
    }
    Ok((
        request,
        Fingerprint::new(fingerprint).map_err(|_| RuntimeError::InvalidIdentifier)?,
    ))
}
