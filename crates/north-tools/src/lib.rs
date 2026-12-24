//! Canonical tool identities shared by the North standard domains.
//!
//! A tool identity is the publishing extension established by host
//! provenance plus the local tool name. The full Tools standard domain
//! (providers, discovery, selection and composition) is extracted
//! separately; these identities live here now because the Conversations
//! evidence contract already references them.

mod identity;

pub use identity::{InvalidGroupId, ToolGroupId, ToolId};
