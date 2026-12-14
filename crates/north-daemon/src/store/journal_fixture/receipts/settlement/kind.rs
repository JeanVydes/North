//! Persist only the intent identity required after reservation; no command payload.
use super::super::{OperationIntent, Response, ResultOf, ValueRef, codec, invalid};
use raep_types::{ErrorCode, InteractionId, OperationContractId, SessionId, StandardErrorCode};

#[derive(PartialEq)]
pub(in super::super) enum Kind {
    Command,
    Submission,
    Invocation(OperationContractId),
    Interaction(InteractionId),
}

impl Kind {
    pub(in super::super) fn of(intent: &OperationIntent) -> Self {
        match intent {
            OperationIntent::Command => Self::Command,
            OperationIntent::Submission { .. } => Self::Submission,
            OperationIntent::Invocation { contract } => Self::Invocation(contract.clone()),
            OperationIntent::RespondInteraction { interaction, .. } => {
                Self::Interaction(interaction.clone())
            }
        }
    }

    pub(in super::super) fn name(&self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Submission => "submission",
            Self::Invocation(_) => "invocation",
            Self::Interaction(_) => "interaction",
        }
    }

    pub(in super::super) fn reference(&self) -> ResultOf<Option<Vec<u8>>> {
        match self {
            Self::Command | Self::Submission => Ok(None),
            Self::Invocation(id) => codec::encode_record(id).map(Some),
            Self::Interaction(id) => codec::encode_record(id).map(Some),
        }
    }

    pub(in super::super) fn read(name: ValueRef<'_>, id: ValueRef<'_>) -> ResultOf<Self> {
        match (
            name.as_str()
                .map_err(|_| invalid("invalid operation kind"))?,
            id,
        ) {
            ("command", ValueRef::Null) => Ok(Self::Command),
            ("submission", ValueRef::Null) => Ok(Self::Submission),
            ("invocation", ValueRef::Blob(bytes)) => {
                codec::decode_record(bytes).map(Self::Invocation)
            }
            ("interaction", ValueRef::Blob(bytes)) => {
                codec::decode_record(bytes).map(Self::Interaction)
            }
            _ => Err(invalid("invalid receipt intent")),
        }
    }

    pub(in super::super) fn validate(
        &self,
        outcome: &Response,
        session: &SessionId,
    ) -> ResultOf<()> {
        match (self, outcome) {
            // Uncertainty retains the original input or claim. Only mark_operation_indeterminate may record it.
            (_, Response::Rejected(error))
                if error.code == ErrorCode::Standard(StandardErrorCode::Indeterminate) =>
            {
                Err(invalid("indeterminate is not a definitive receipt"))
            }
            (Self::Command, Response::Closed(id)) if id == session => Ok(()),
            (Self::Interaction(id), Response::InteractionReceived(received)) if received == id => {
                Ok(())
            }
            (_, Response::Rejected(_))
            | (Self::Submission, Response::Accepted(_))
            | (Self::Invocation(_), Response::Invoked(_))
            | (
                Self::Command,
                Response::CancellationRequested(_)
                | Response::Steered(_)
                | Response::InputReceived(_)
                | Response::Transferred(_),
            ) => Ok(()),
            _ => Err(invalid("receipt does not match its operation")),
        }
    }
}
