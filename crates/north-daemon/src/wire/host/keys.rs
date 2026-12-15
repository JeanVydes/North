//! Stable RAEP request identity and its host binding.
use north_runtime::{Fingerprint, RequestKey, Submission};
use raep_ports::{InvocationContext, RuntimeError};
use raep_types::{ExecutionId, ResourceRef, SessionId};
use sha2::{Digest, Sha256};
use std::fmt::Write;

// Host scopes keys by owner. Frame IDs, connection IDs and rotating credentials
// are not semantic identity. Lengths avoid ambiguity even for opaque Unicode IDs.
pub(super) fn identity(
    ctx: &InvocationContext,
    binding: &[u8; 32],
) -> Result<(RequestKey, Fingerprint), RuntimeError> {
    let (kind, resource) = match ctx.key().resource() {
        ResourceRef::Agent(id) => ("request.attach:create:agent", id.as_str()),
        ResourceRef::Session(id) => ("request.submit:session", id.as_str()),
        _ => return Err(RuntimeError::InvalidIdentifier),
    };
    let mut digest = Sha256::new();
    for s in ["north:raep:2", kind, resource, ctx.invocation().as_str()] {
        let len = u64::try_from(s.len()).map_err(|_| RuntimeError::InvalidIdentifier)?;
        digest.update(len.to_be_bytes());
        digest.update(s.as_bytes());
    }
    let request = RequestKey::new(format!("{:x}", digest.finalize()))
        .map_err(|_| RuntimeError::InvalidIdentifier)?;
    // A binding change must conflict on the *same* Submit key, not create
    // another intent. An Attach/Create is independent of provider selection.
    if matches!(ctx.key().resource(), ResourceRef::Session(_)) {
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

pub(super) fn submission(
    ctx: &InvocationContext,
    session: &SessionId,
    binding: &[u8; 32],
) -> Result<Submission, RuntimeError> {
    let (key, fingerprint) = identity(ctx, binding)?;
    Ok(Submission::new(
        Some(super::session_id(session)?),
        key,
        fingerprint,
        super::execution_id(&ExecutionId::generate())?,
    ))
}
