//! Atomic operation projection, independent of replay eviction.
use super::{Error, Intent, MAX, Operation, Result, Session, State, invalid};
use raep_core::{Fingerprint, OperationKey};
use raep_ports::{
    DurableAdmission as Admission, OperationIntent, OperationReservation, PendingExecution,
    PendingSubmission,
};
use raep_types::{InvocationOutcome, Response};
impl Session {
    pub fn reserve(&mut self, r: &OperationReservation) -> Result<Admission> {
        if r.retention_millis <= 0 {
            return Err(invalid("nonpositive receipt retention"));
        }
        let cutoff = r.now_millis.saturating_sub(r.retention_millis);
        self.operations.retain(|key, op| {
            !matches!(op.state,State::Settled(_,at) if at<cutoff)
                || self.runs.values().any(|run| &run.key == key)
        });
        if let Some(op) = self.operations.get_mut(&r.key) {
            return Ok(op.classify(r));
        }
        if !r.allow_effect {
            return Ok(Admission::EffectLimit);
        }
        if self.operations.len() >= MAX {
            return Err(Error::Capacity { max: MAX });
        }
        let intent = match &r.intent {
            OperationIntent::Submission { input, negotiated } => {
                Intent::Submission(Box::new(PendingSubmission {
                    key: r.key.clone(),
                    fingerprint: r.fingerprint.clone(),
                    input: (**input).clone(),
                    negotiated: negotiated.clone(),
                }))
            }
            OperationIntent::Invocation { contract } => Intent::Invocation(contract.clone()),
            OperationIntent::RespondInteraction {
                interaction,
                answer,
            } => {
                if let Err(reason) =
                    self.header
                        .interactions
                        .claim(&r.key, interaction, answer, r.now_millis)
                {
                    return Ok(Admission::InteractionDenied(reason));
                }
                Intent::Interaction(interaction.clone())
            }
            OperationIntent::Command => Intent::Command,
        };
        self.header.retired = false;
        self.operations.insert(
            r.key.clone(),
            Operation {
                key: r.key.clone(),
                fingerprint: r.fingerprint.clone(),
                state: State::Active(intent),
            },
        );
        Ok(Admission::Fresh)
    }

    fn open(&mut self, key: &OperationKey, fp: &Fingerprint) -> Result<&mut Operation> {
        self.operations
            .get_mut(key)
            .filter(|op| &op.fingerprint == fp && !matches!(op.state, State::Settled(..)))
            .ok_or_else(|| invalid("no matching open reservation"))
    }
    pub fn interrupt(&mut self, key: &OperationKey, fp: &Fingerprint) -> Result<()> {
        self.open(key, fp)?.interrupt();
        Ok(())
    }
    pub fn settle(
        &mut self,
        key: &OperationKey,
        fp: &Fingerprint,
        outcome: &Response,
        at: i64,
    ) -> Result<()> {
        let op = self.open(key, fp)?;
        let intent =
            match std::mem::replace(&mut op.state, State::Settled(Box::new(outcome.clone()), at)) {
                State::Active(i) | State::Unknown(i) => i,
                State::Settled(..) => return Err(invalid("receipt already committed")),
            };
        let started = match (intent, outcome) {
            (Intent::Interaction(id), _) => {
                self.header.interactions.settle(key, &id, outcome)?;
                None
            }
            (Intent::Submission(_), Response::Accepted(receipt)) => {
                Some((&receipt.execution, None))
            }
            (Intent::Submission(_), Response::Rejected(_)) => None,
            (Intent::Invocation(contract), Response::Invoked(InvocationOutcome::Started(id))) => {
                Some((id, Some(contract)))
            }
            (Intent::Submission(_), _)
            | (
                _,
                Response::Accepted(_)
                | Response::InteractionReceived(_)
                | Response::Invoked(InvocationOutcome::Started(_)),
            ) => return Err(invalid("outcome does not match reservation")),
            _ => None,
        };
        if let Some((id, contract)) = started {
            let run = PendingExecution {
                execution_id: id.clone(),
                key: key.clone(),
                cursor: None,
                output_cursor: None,
                last_lifecycle: None,
                contract,
            };
            if self.runs.insert(id.clone(), run).is_some() {
                return Err(invalid("duplicate execution"));
            }
        }
        Ok(())
    }
}
impl Operation {
    pub(super) fn interrupt(&mut self) {
        if matches!(self.state, State::Active(_)) {
            let State::Active(intent) =
                std::mem::replace(&mut self.state, State::Unknown(Intent::Command))
            else {
                return;
            };
            self.state = State::Unknown(intent);
        }
    }
    fn classify(&mut self, r: &OperationReservation) -> Admission {
        if self.fingerprint != r.fingerprint {
            return Admission::Conflict;
        }
        match &self.state {
            State::Active(_) => Admission::InFlight,
            State::Settled(outcome, _) => Admission::Replayed {
                outcome: outcome.clone(),
            },
            State::Unknown(Intent::Interaction(_)) => Admission::Indeterminate,
            State::Unknown(_) if !r.retry_with_stable_key => Admission::Indeterminate,
            State::Unknown(_) if !r.allow_effect => Admission::EffectLimit,
            State::Unknown(_) => {
                let State::Unknown(intent) =
                    std::mem::replace(&mut self.state, State::Active(Intent::Command))
                else {
                    return Admission::Indeterminate;
                };
                self.state = State::Active(intent);
                Admission::Reclaimed
            }
        }
    }
}

impl Operation {
    // Only the in-flight close request itself can remain when the host
    // commits its closed state. RAEP encodes Close as a command intent.
    pub(in crate::journal) fn close_admission(&self) -> bool {
        matches!(self.state, State::Active(Intent::Command))
    }

    pub(in crate::journal) fn unresolved(&self) -> bool {
        !matches!(self.state, State::Settled(..))
    }

    pub(in crate::journal) fn validate(&self) -> Result<()> {
        if let State::Active(Intent::Submission(input)) | State::Unknown(Intent::Submission(input)) =
            &self.state
            && (input.key != self.key || input.fingerprint != self.fingerprint)
        {
            return Err(invalid("submission identity differs from reservation"));
        }
        Ok(())
    }

    pub(in crate::journal) fn tracks(&self, run: &PendingExecution) -> bool {
        let State::Settled(outcome, _) = &self.state else {
            return false;
        };
        match outcome.as_ref() {
            Response::Accepted(receipt) => {
                run.contract.is_none() && run.execution_id == receipt.execution
            }
            Response::Invoked(InvocationOutcome::Started(id)) => {
                run.contract.is_some() && &run.execution_id == id
            }
            _ => false,
        }
    }
}
