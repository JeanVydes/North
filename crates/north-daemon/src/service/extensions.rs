//! Extension composition handed to the daemon service path.

/// Validated registrations and their instance root.
pub(super) struct ExtensionSetup {
    pub(super) registrations: Vec<north_extension_host::Registration>,
    pub(super) root: north_extension_host::InstanceRoot,
}
