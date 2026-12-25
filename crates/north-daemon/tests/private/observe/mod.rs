//! Regression oracles for the native-stream projection: every Norte
//! stream event is forwarded verbatim, usage goes to the usage event,
//! and settlement framing survives replay from any cursor position.

use super::position::visible;
use super::*;
use norte::StreamEvent;
use norte_core::{
    CallId, Citation, CitationSource, ContinuityFragment, ContinuityScope, ContinuitySemantics,
    ContinuityToken, ExtensionPart, FinishReason, MediaKind, MediaMetadata, MimeType, Part,
    ProviderTool, ReasoningPart, ReasoningVisibility, TextPart, ToolResultPart, Usage, WireFamily,
};
use north_domain::NorthMessageEvent;
use north_runtime::{
    Cursor, Fingerprint, Observation, Outcome, PrincipalId, RequestKey, ScopeId, Submission,
    supervisor::{BoundModel, Supervisor},
};
use north_store_memory::Memory;
use raep_types::{
    ErrorCode, Event, ExecutionLifecycle, ExecutionObservation, ExecutionObservationPayload,
    ExecutionOutcome, Observed, StandardErrorCode,
};
use std::{num::NonZeroUsize, sync::atomic::Ordering, time::Duration};
use tokio_util::sync::CancellationToken;

#[path = "../../supervision_parity/model.rs"]
mod model;

type Check<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn native(event: StreamEvent) -> Observation {
    Observation::Inference(Box::new(event))
}

fn ready() -> Position {
    Position {
        cursor: Cursor::new(1),
        progress: Progress::BeforeMessage,
        reasoning: BTreeMap::new(),
    }
}

fn opened() -> Position {
    Position {
        cursor: Cursor::new(2),
        progress: Progress::Opened,
        reasoning: BTreeMap::new(),
    }
}

mod native_events;
mod policy;
mod stream;
