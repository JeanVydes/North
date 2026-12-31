//! Bounded, presentation-agnostic tracker for executions and open interactions.
//!
//! Tracks observable host state without inventing a second authority, lifecycle,
//! or storage engine. Consumers project [`TrackedExecution`] and
//! [`PendingInteraction`] into whichever interface they implement (CLI lines,
//! TUI state, web view models, native widgets, or automation).

use crate::errors::TrackerError;
use north_domain::{
    ActivitySet, DomainExecutionObservation, Event, ExecutionId, ExecutionLifecycle,
    ExecutionOutcome, InteractionEvent, InteractionId, NorthInteractionRequest, Usage,
};
use std::collections::{BTreeMap, VecDeque};
use std::num::NonZeroUsize;

/// Bounds enforced by [`ExecutionTracker`].
#[derive(Clone, Copy, Debug)]
pub struct TrackerLimits {
    /// Maximum tracked executions (active plus retained settled entries).
    pub max_executions: NonZeroUsize,
    /// Maximum simultaneously open interaction challenges.
    pub max_interactions: NonZeroUsize,
}

impl Default for TrackerLimits {
    fn default() -> Self {
        Self {
            max_executions: NonZeroUsize::new(256).unwrap_or(NonZeroUsize::MIN),
            max_interactions: NonZeroUsize::new(64).unwrap_or(NonZeroUsize::MIN),
        }
    }
}

/// Observable phase of one tracked execution.
#[derive(Clone, Debug, PartialEq)]
pub enum ExecutionPhase {
    /// Accepted by the host and awaiting activity or completion.
    Accepted,
    /// Queued waiting for runtime capacity.
    Queued {
        /// Queue position when known by the host.
        position: Option<u32>,
    },
    /// Execution is actively running.
    Active,
    /// Cancellation was requested and settlement is still pending.
    Cancelling,
    /// The host could not confirm the execution state without discarding uncertainty.
    UnknownState,
    /// Execution reached a host-confirmed terminal outcome.
    Settled(ExecutionOutcome),
}

/// Read-only snapshot of one execution observed through the stream.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackedExecution {
    /// Host-issued execution identifier.
    pub id: ExecutionId,
    /// Latest host-reported lifecycle phase.
    pub phase: ExecutionPhase,
    /// Latest active presence markers reported by the host.
    pub activities: ActivitySet,
    /// Latest usage report for this execution, when provided.
    pub usage: Option<Usage>,
}

/// Open interaction challenge waiting for at most one consumer answer.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingInteraction {
    /// Unique interaction identifier.
    pub id: InteractionId,
    /// Execution that opened this interaction.
    pub execution: ExecutionId,
    /// Domain-typed challenge payload.
    pub request: NorthInteractionRequest,
}

/// Bounded in-memory projection of executions and open interactions.
pub struct ExecutionTracker {
    limits: TrackerLimits,
    executions: BTreeMap<ExecutionId, TrackedExecution>,
    settled_order: VecDeque<ExecutionId>,
    interactions: BTreeMap<InteractionId, PendingInteraction>,
}

impl ExecutionTracker {
    /// Creates an empty tracker enforcing `limits`.
    #[must_use]
    pub fn new(limits: TrackerLimits) -> Self {
        Self {
            limits,
            executions: BTreeMap::new(),
            settled_order: VecDeque::new(),
            interactions: BTreeMap::new(),
        }
    }

    /// Records a host-accepted execution before its first observation arrives.
    ///
    /// # Errors
    /// Returns [`TrackerError::Capacity`] when the active execution bound is full.
    pub fn record_accepted(&mut self, id: ExecutionId) -> Result<(), TrackerError> {
        if self.executions.contains_key(&id) {
            return Ok(());
        }
        self.ensure_execution_slot()?;
        self.executions.insert(
            id.clone(),
            TrackedExecution {
                id,
                phase: ExecutionPhase::Accepted,
                activities: ActivitySet::default(),
                usage: None,
            },
        );
        Ok(())
    }

    /// Updates tracked state from one delivered North event.
    ///
    /// # Errors
    /// Returns [`TrackerError::Capacity`] if an active execution or interaction
    /// limit cannot be satisfied by evicting already-settled entries.
    #[allow(
        clippy::too_many_lines,
        reason = "exhaustive event lifecycle state machine update"
    )]
    pub fn apply_event(&mut self, event: &Event) -> Result<(), TrackerError> {
        match event {
            Event::Execution(payload) => {
                let id = payload.execution_id.clone();
                if !self.executions.contains_key(&id) {
                    self.ensure_execution_slot()?;
                    self.executions.insert(
                        id.clone(),
                        TrackedExecution {
                            id: id.clone(),
                            phase: ExecutionPhase::Accepted,
                            activities: ActivitySet::default(),
                            usage: None,
                        },
                    );
                }
                if let Some(entry) = self.executions.get_mut(&id) {
                    match &payload.observation {
                        DomainExecutionObservation::Lifecycle(ExecutionLifecycle::Admitted) => {}
                        DomainExecutionObservation::Lifecycle(ExecutionLifecycle::Queued {
                            position,
                        }) => {
                            if !matches!(entry.phase, ExecutionPhase::Settled(_)) {
                                entry.phase = ExecutionPhase::Queued {
                                    position: *position,
                                };
                            }
                        }
                        DomainExecutionObservation::Lifecycle(ExecutionLifecycle::Active) => {
                            if !matches!(entry.phase, ExecutionPhase::Settled(_)) {
                                entry.phase = ExecutionPhase::Active;
                            }
                        }
                        DomainExecutionObservation::Lifecycle(ExecutionLifecycle::Cancelling) => {
                            if !matches!(entry.phase, ExecutionPhase::Settled(_)) {
                                entry.phase = ExecutionPhase::Cancelling;
                            }
                        }
                        DomainExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                            outcome,
                        }) => {
                            if !matches!(entry.phase, ExecutionPhase::Settled(_)) {
                                entry.phase = ExecutionPhase::Settled(outcome.clone());
                                if !self.settled_order.contains(&id) {
                                    self.settled_order.push_back(id.clone());
                                }
                                self.interactions
                                    .retain(|_, pending| pending.execution != id);
                            }
                        }
                        DomainExecutionObservation::Activities(set) => {
                            entry.activities = set.clone();
                        }
                        DomainExecutionObservation::UnknownState { .. } => {
                            if !matches!(entry.phase, ExecutionPhase::Settled(_)) {
                                entry.phase = ExecutionPhase::UnknownState;
                            }
                        }
                    }
                }
                Ok(())
            }
            Event::Usage(observed) => {
                if let Some(entry) = self.executions.get_mut(&observed.execution) {
                    entry.usage = Some(observed.value.clone());
                }
                Ok(())
            }
            Event::Interaction(observed) => match &observed.value {
                InteractionEvent::Opened(opened) => {
                    if self.interactions.contains_key(&opened.id) {
                        return Ok(());
                    }
                    if self.interactions.len() >= self.limits.max_interactions.get() {
                        return Err(TrackerError::Capacity("max open interactions reached"));
                    }
                    self.interactions.insert(
                        opened.id.clone(),
                        PendingInteraction {
                            id: opened.id.clone(),
                            execution: observed.execution.clone(),
                            request: opened.request.clone(),
                        },
                    );
                    Ok(())
                }
                InteractionEvent::Resolved(id)
                | InteractionEvent::Expired(id)
                | InteractionEvent::Cancelled(id) => {
                    self.interactions.remove(id);
                    Ok(())
                }
            },
            Event::Message(_)
            | Event::Withheld(_)
            | Event::Reasoning(_)
            | Event::Tool(_)
            | Event::OperationResult(_)
            | Event::Steering(_)
            | Event::Presentation(_)
            | Event::Extension(_) => Ok(()),
        }
    }

    /// Looks up one execution by identifier.
    #[must_use]
    pub fn execution(&self, id: &ExecutionId) -> Option<&TrackedExecution> {
        self.executions.get(id)
    }

    /// Iterates over all currently tracked executions.
    pub fn executions(&self) -> impl Iterator<Item = &TrackedExecution> {
        self.executions.values()
    }

    /// Iterates over all open interaction challenges.
    pub fn pending_interactions(&self) -> impl Iterator<Item = &PendingInteraction> {
        self.interactions.values()
    }

    /// Count of executions that have not yet settled.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.executions
            .values()
            .filter(|entry| !matches!(entry.phase, ExecutionPhase::Settled(_)))
            .count()
    }

    fn ensure_execution_slot(&mut self) -> Result<(), TrackerError> {
        while self.executions.len() >= self.limits.max_executions.get() {
            let Some(oldest) = self.settled_order.pop_front() else {
                return Err(TrackerError::Capacity("max active executions reached"));
            };
            self.executions.remove(&oldest);
        }
        Ok(())
    }
}
