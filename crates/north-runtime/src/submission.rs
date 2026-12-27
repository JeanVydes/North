//! Scoped execution submission identity and retention policy.

use crate::{
    AdmissionGeneration, ExecutionId, Fingerprint, InvalidInput, RequestKey, RetentionPolicy,
    SessionId,
};

/// Commits to the exact input and validated binding; its prompt stays with the sole dispatcher.
#[derive(Clone, Debug)]
pub struct Submission {
    session: Option<SessionId>,
    key: RequestKey,
    fingerprint: Fingerprint,
    execution: ExecutionId,
    retention: Option<RetentionPolicy>,
    generation: AdmissionGeneration,
    explicit_generation: bool,
    require_observation_ack: bool,
}

impl PartialEq for Submission {
    fn eq(&self, other: &Self) -> bool {
        self.session == other.session
            && self.key == other.key
            && self.fingerprint == other.fingerprint
            && self.execution == other.execution
            && self.retention == other.retention
            && self.generation == other.generation
    }
}

impl Eq for Submission {}

impl Submission {
    /// Associates an unused execution ID with the scoped request key.
    #[must_use]
    pub const fn new(
        session: Option<SessionId>,
        key: RequestKey,
        fingerprint: Fingerprint,
        execution: ExecutionId,
    ) -> Self {
        Self {
            session,
            key,
            fingerprint,
            execution,
            retention: None,
            generation: AdmissionGeneration::INITIAL,
            explicit_generation: false,
            require_observation_ack: false,
        }
    }

    /// Requires durable consumer acknowledgment of observations before reclamation.
    #[must_use]
    pub const fn with_observation_ack(mut self) -> Self {
        self.require_observation_ack = true;
        self
    }

    /// Returns whether this execution's observations are pinned until acknowledged.
    #[must_use]
    pub const fn requires_observation_ack(&self) -> bool {
        self.require_observation_ack
    }

    /// Monotonic admission generation bound to this submission.
    #[must_use]
    pub const fn generation(&self) -> AdmissionGeneration {
        self.generation
    }

    /// Returns whether the caller explicitly pinned an admission generation.
    #[must_use]
    pub const fn has_explicit_generation(&self) -> bool {
        self.explicit_generation
    }

    /// Assigns the admission generation epoch for this submission.
    #[must_use]
    pub const fn with_generation(mut self, generation: AdmissionGeneration) -> Self {
        self.generation = generation;
        self.explicit_generation = true;
        self
    }

    pub(crate) const fn assign_generation(mut self, generation: AdmissionGeneration) -> Self {
        self.generation = generation;
        self
    }

    pub(crate) fn with_bound_fingerprint(mut self, fingerprint: Fingerprint) -> Self {
        self.fingerprint = fingerprint;
        self
    }

    /// Result policy included in authoritative receipt equality, when present.
    #[must_use]
    pub const fn retention(&self) -> Option<&RetentionPolicy> {
        self.retention.as_ref()
    }

    /// Request pre-effect reservation for a behavior’s exact retained result.
    /// A session must opt into release of its body on Close.
    ///
    /// # Errors
    /// Rejects a lifetime that does not match this submission's session scope.
    pub fn with_retention(mut self, policy: RetentionPolicy) -> Result<Self, InvalidInput> {
        if policy.lifetime().is_sessioned() != self.session.is_some() {
            return Err(InvalidInput::ResultScope);
        }
        self.retention = Some(policy);
        Ok(self)
    }

    /// Optional grouping. Embedded execution does not require a session.
    #[must_use]
    pub fn session(&self) -> Option<&SessionId> {
        self.session.as_ref()
    }

    /// Stable key scoped to the owner, operation and optional session.
    #[must_use]
    pub const fn key(&self) -> &RequestKey {
        &self.key
    }

    /// Commitment to the effective request, excluding the proposed execution ID.
    #[must_use]
    pub const fn fingerprint(&self) -> &Fingerprint {
        &self.fingerprint
    }

    /// Candidate ID, discarded when an identical request already exists.
    #[must_use]
    pub const fn execution(&self) -> &ExecutionId {
        &self.execution
    }
}
