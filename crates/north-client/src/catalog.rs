//! Immutable discovery catalog snapshot for one North instance.

use north_domain::{
    AgentDescriptor, AgentId, CapabilitySet, DiscoveryResult, HelloLimits, OperationContractId,
    OperationDescriptor, ResourceKind,
};

/// Read-only view of the agents, operations, capabilities, and limits discovered
/// on a single negotiated connection.
///
/// Descriptors are visibility metadata only; they never confer host authority.
#[derive(Clone, Debug)]
pub struct InstanceCatalog {
    discovery: DiscoveryResult,
    capabilities: CapabilitySet,
    limits: HelloLimits,
}

impl InstanceCatalog {
    /// Builds a catalog snapshot from a discovery reply and handshake metadata.
    #[must_use]
    pub fn new(
        discovery: DiscoveryResult,
        capabilities: CapabilitySet,
        limits: HelloLimits,
    ) -> Self {
        Self {
            discovery,
            capabilities,
            limits,
        }
    }

    /// Raw RAEP discovery result for consumers that need every wire field.
    #[must_use]
    pub fn raw(&self) -> &DiscoveryResult {
        &self.discovery
    }

    /// Negotiated server capabilities for this connection generation.
    #[must_use]
    pub fn capabilities(&self) -> &CapabilitySet {
        &self.capabilities
    }

    /// Effective frame and replay limits advertised by the server.
    #[must_use]
    pub fn limits(&self) -> &HelloLimits {
        &self.limits
    }

    /// All discovered agent descriptors.
    #[must_use]
    pub fn agents(&self) -> &[AgentDescriptor] {
        &self.discovery.agents
    }

    /// Looks up one discovered agent by exact identifier.
    #[must_use]
    pub fn agent(&self, id: &AgentId) -> Option<&AgentDescriptor> {
        self.discovery
            .agents
            .iter()
            .find(|descriptor| &descriptor.agent.id == id)
    }

    /// All discovered operation descriptors.
    #[must_use]
    pub fn operations(&self) -> &[OperationDescriptor] {
        &self.discovery.operations
    }

    /// Looks up a unique discovered operation contract.
    ///
    /// Returns `None` if the contract is absent or appears more than once.
    #[must_use]
    pub fn operation(&self, contract: &OperationContractId) -> Option<&OperationDescriptor> {
        let mut matches = self
            .discovery
            .operations
            .iter()
            .filter(|descriptor| &descriptor.id == contract);
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(first)
    }

    /// Whether the uniquely discovered operation declares support for `resource_kind`.
    #[must_use]
    pub fn supports_resource(
        &self,
        contract: &OperationContractId,
        resource_kind: &ResourceKind,
    ) -> bool {
        self.operation(contract)
            .is_some_and(|descriptor| descriptor.resources.contains(resource_kind))
    }
}
