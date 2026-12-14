//! Single-attempt transitions. Apply to a validated snapshot inside a store CAS.

use crate::{Delta, InvalidInput};

#[cfg(test)]
mod tests;

macro_rules! position {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u64);

        impl $name {
            /// Rehydrates an exact position; zero is the initial position.
            #[must_use]
            pub const fn new(value: u64) -> Self {
                Self(value)
            }

            /// Raw counter at the persistence boundary.
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }

            fn successor(self) -> Result<Self, InvalidTransition> {
                self.0
                    .checked_add(1)
                    .map(Self)
                    .ok_or(InvalidTransition::Exhausted)
            }
        }
    };
}

position!(Revision, "CAS token advanced by every committed change.");
position!(
    Cursor,
    "Host observation position, not a transport acknowledgment."
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TokenCount(u64);

/// Final available snapshot of billable-unit counts for a single attempt.
/// Missing counters remain unknown; do not add cumulative reports together.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    input: Option<TokenCount>,
    output: Option<TokenCount>,
}

impl Usage {
    /// Projects reported token counts without estimating missing values.
    #[must_use]
    pub fn new(input: Option<u64>, output: Option<u64>) -> Self {
        Self {
            input: input.map(TokenCount),
            output: output.map(TokenCount),
        }
    }

    /// Reported input tokens, including any cache subset.
    #[must_use]
    pub fn input(self) -> Option<u64> {
        self.input.map(|n| n.0)
    }

    /// Reported output tokens.
    #[must_use]
    pub fn output(self) -> Option<u64> {
        self.output.map(|n| n.0)
    }
}

/// Only conclusive evidence permits an ordinary success or failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Confirmed successful completion after stream drain.
    Completed,
    /// Confirmed failure; a timeout alone is insufficient.
    Failed,
    /// No dispatch occurred, or cancellation was independently confirmed.
    Cancelled,
    /// An effect could have started, but its outcome is not established.
    Indeterminate,
}

/// Authoritative execution state independent of observers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Stable receipt exists; no dispatch intent has been committed.
    Admitted,
    /// Dispatch intent committed; the external effect may have started.
    Active,
    /// Cancellation requested; the external outcome is still unknown.
    Cancelling,
    /// No further transitions are legal.
    Terminal(Outcome),
}

/// Mutation requested by the supervisor, never by an observer.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    /// Reserve the sole attempt before any external request.
    Start,
    /// Persist one bounded text fragment.
    Append(Delta),
    /// Record cancellation; after dispatch this does not establish its outcome.
    Cancel,
    /// Supply the best supported outcome and the latest known counters.
    Settle(Outcome, Usage),
    /// Reconcile abandoned work under exclusive ownership during startup.
    Recover,
}

/// Durable host observation, not a delivery receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Observation {
    /// The attempt is reserved.
    Started,
    /// A fragment retained even in a partial result.
    Text(Delta),
    /// Settlement; the same commit records any usage.
    Terminal(Outcome),
}

/// Errors raised before committing a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidTransition {
    /// Not legal for this lifecycle state.
    #[error("change incompatible with execution state")]
    State,
    /// Observation or revision position would wrap.
    #[error("execution counter exhausted")]
    Exhausted,
}

/// Last committed state and the position of its newest public observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    revision: Revision,
    cursor: Cursor,
    state: State,
    usage: Usage,
}

impl Snapshot {
    /// Initial state atomically inserted with a fresh receipt.
    #[must_use]
    pub fn admitted() -> Self {
        Self {
            revision: Revision::new(0),
            cursor: Cursor::new(0),
            state: State::Admitted,
            usage: Usage::default(),
        }
    }

    /// Checks the persisted counters and lifecycle before allowing transitions.
    /// A running cancellation advances only revision, at most once.
    ///
    /// # Errors
    /// Rejects positions or usage inconsistent with the stored state.
    pub fn restore(
        revision: Revision,
        cursor: Cursor,
        state: State,
        usage: Usage,
    ) -> Result<Self, InvalidInput> {
        let position = cursor.get();
        let gap = revision.get().checked_sub(position);
        let coherent = match state {
            State::Admitted => position == 0 && gap == Some(0),
            State::Active => position > 0 && gap == Some(0),
            State::Cancelling => position > 0 && gap == Some(1),
            State::Terminal(Outcome::Cancelled) if position == 1 => gap == Some(0),
            State::Terminal(_) => position >= 2 && matches!(gap, Some(0 | 1)),
        };
        if !coherent
            || (position < 2 || !matches!(state, State::Terminal(_))) && usage != Usage::default()
        {
            return Err(InvalidInput::Snapshot);
        }
        Ok(Self {
            revision,
            cursor,
            state,
            usage,
        })
    }

    /// Expected revision for the next atomic mutation.
    #[must_use]
    pub const fn revision(self) -> Revision {
        self.revision
    }

    /// The last recorded observation position, or zero before any observation.
    #[must_use]
    pub const fn cursor(self) -> Cursor {
        self.cursor
    }

    /// Committed lifecycle, not a transport acknowledgment.
    #[must_use]
    pub const fn state(self) -> State {
        self.state
    }

    /// At most one usage snapshot per execution.
    #[must_use]
    pub const fn usage(self) -> Usage {
        self.usage
    }

    /// Computes a candidate state and its optional public observation.
    /// Commit both atomically at the returned cursor before exposing either.
    ///
    /// # Errors
    /// Rejects illegal changes and counter exhaustion without mutating state.
    pub fn advance(
        &self,
        change: Change,
    ) -> Result<(Self, Option<Observation>), InvalidTransition> {
        let mut next = *self;
        let event = match (self.state, change) {
            (State::Admitted, Change::Start) => {
                next.state = State::Active;
                Some(Observation::Started)
            }
            (State::Active, Change::Cancel) => {
                next.state = State::Cancelling;
                None
            }
            (State::Active | State::Cancelling, Change::Append(delta)) => {
                Some(Observation::Text(delta))
            }
            (State::Admitted, Change::Cancel | Change::Recover) => {
                Some(Observation::Terminal(Outcome::Cancelled))
            }
            (State::Active | State::Cancelling, Change::Recover) => {
                Some(Observation::Terminal(Outcome::Indeterminate))
            }
            (State::Active | State::Cancelling, Change::Settle(outcome, usage)) => {
                next.usage = usage;
                Some(Observation::Terminal(outcome))
            }
            (State::Admitted, Change::Append(_) | Change::Settle(_, _))
            | (State::Active | State::Cancelling, Change::Start)
            | (State::Cancelling, Change::Cancel)
            | (State::Terminal(_), _) => return Err(InvalidTransition::State),
        };
        if let Some(Observation::Terminal(outcome)) = event {
            next.state = State::Terminal(outcome);
        }
        next.revision = self.revision.successor()?;
        if event.is_some() {
            next.cursor = self.cursor.successor()?;
        }
        Ok((next, event))
    }
}
