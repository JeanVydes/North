//! Protocol projection. These records never own a host execution or a grant.
use super::{Error, Result, invalid, now, unavailable};
use raep_core::{Fingerprint, OperationKey};
use raep_ports::{
    InteractionLedger, JournalEntry, JournalRecovery, OwnershipLease, PendingExecution,
    PendingSubmission, PendingWork,
};
use raep_types::{ExecutionId, InteractionId, OperationContractId, Response, StreamId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

pub(super) const MAX: usize = 128;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Header {
    pub namespace: super::Namespace,
    pub resource: String,
    pub lease: Option<OwnershipLease>,
    pub fence: u64,
    pub retired: bool,
    pub stream: StreamId,
    pub high: u64,
    pub interactions: InteractionLedger,
}

pub(super) struct Session {
    pub header: Header,
    pub entries: VecDeque<JournalEntry>,
    pub operations: BTreeMap<OperationKey, Operation>,
    pub runs: BTreeMap<ExecutionId, PendingExecution>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Operation {
    pub key: OperationKey,
    pub fingerprint: Fingerprint,
    state: State,
}
#[derive(Serialize, Deserialize)]
enum State {
    #[serde(rename = "active")]
    Active(Intent),
    #[serde(rename = "unsure")]
    Unknown(Intent),
    Settled(Box<Response>, i64),
}
#[derive(Serialize, Deserialize)]
enum Intent {
    Submission(Box<PendingSubmission>),
    Invocation(OperationContractId),
    Interaction(InteractionId),
    Command,
}

impl Session {
    pub fn new(namespace: &super::Namespace, resource: &str) -> Self {
        Self {
            header: Header {
                namespace: namespace.clone(),
                resource: resource.into(),
                lease: None,
                fence: 0,
                retired: false,
                stream: StreamId::generate(),
                high: 0,
                interactions: InteractionLedger::default(),
            },
            entries: VecDeque::new(),
            operations: BTreeMap::new(),
            runs: BTreeMap::new(),
        }
    }
    pub fn retire(&mut self) {
        let mut next = Self::new(&self.header.namespace, &self.header.resource);
        next.header.retired = true;
        next.header.fence = self.header.fence;
        next.header.lease = self.header.lease.take();
        *self = next;
    }
    pub fn check(&self, token: u64) -> Result<()> {
        let at = now()?;
        if self.header.lease.as_ref().is_some_and(|lease| {
            lease.resource == self.header.resource
                && lease.fencing_token == token
                && token == self.header.fence
                && lease.expires_at_millis > at
        }) {
            Ok(())
        } else {
            Err(Error::StaleOwner {
                fencing_token: token,
            })
        }
    }

    pub fn append(&mut self, entry: JournalEntry) -> Result<()> {
        entry.validate()?;
        if entry.stream() != &self.header.stream || entry.session().as_str() != self.header.resource
        {
            return Err(invalid("incorrect stream identity"));
        }
        let expected = self
            .header
            .high
            .checked_add(1)
            .ok_or_else(|| invalid("stream exhausted"))?;
        if entry.sequence() != expected {
            return Err(Error::NonContiguous {
                sequence: entry.sequence(),
                expected,
            });
        }
        let event = &entry.envelope.message;
        if let Some(id) = event.execution() {
            let run = self
                .runs
                .get_mut(id)
                .ok_or_else(|| invalid("untracked execution"))?;
            if entry.operation.as_ref().is_some_and(|key| key != &run.key) {
                return Err(invalid("different operation"));
            }
            run.advance(
                event,
                entry
                    .cursor
                    .as_ref()
                    .ok_or_else(|| invalid("missing execution cursor"))?,
            )?;
            if event.is_terminal() {
                self.runs.remove(id);
            }
        }
        self.header.interactions.observe(event, MAX)?;
        self.header.retired = false;
        self.header.high = expected;
        self.entries.push_back(entry);
        if self.entries.len() > MAX {
            self.entries.pop_front();
        }
        Ok(())
    }

    pub fn pending(&self, max: usize) -> Result<PendingWork> {
        let submissions: Vec<_> =
            self.operations
                .values()
                .filter_map(|op| match &op.state {
                    State::Active(Intent::Submission(s))
                    | State::Unknown(Intent::Submission(s)) => Some((**s).clone()),
                    _ => None,
                })
                .collect();
        if self.runs.len() > max || submissions.len() > max {
            return Err(Error::RecoveryLimit { max });
        }
        Ok(PendingWork {
            executions: self.runs.values().cloned().collect(),
            submissions,
        })
    }
    pub fn recover(&mut self, count: usize, bytes: usize, max: usize) -> Result<JournalRecovery> {
        if count == 0 || bytes == 0 || max == 0 {
            return Err(Error::RecoveryLimit { max: 0 });
        }
        if self.operations.len() > max || self.header.interactions.unresolved_count() > max {
            return Err(Error::RecoveryLimit { max });
        }
        let work = self.pending(max)?;
        let mut entries = Vec::new();
        let mut left = bytes;
        for entry in self.entries.iter().rev().take(count) {
            let size = serde_json::to_vec(&entry.envelope)
                .map_err(unavailable)?
                .len();
            let Some(rest) = left.checked_sub(size) else {
                if entries.is_empty() {
                    return Err(Error::RecoveryLimit { max: bytes });
                }
                break;
            };
            left = rest;
            entries.push(entry.clone());
        }
        entries.reverse();
        for operation in self.operations.values_mut() {
            operation.interrupt();
        }
        Ok(JournalRecovery {
            stream: self.header.stream.clone(),
            high_water: self.header.high,
            entries,
            pending_submissions: work.submissions,
            pending_executions: work.executions,
        })
    }
}

mod operations;
