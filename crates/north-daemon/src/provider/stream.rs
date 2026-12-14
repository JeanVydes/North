//! Single text stream, drained even after Finish. SDK activity has an absolute
//! deadline; the supervisor separately owns the lifetime of a pending write.

use std::time::Duration;

use futures_util::StreamExt;
use norte::{Message, Model, ModelRequest, StreamAccumulator, StreamEvent, StreamLimits};
use north_runtime::Usage;
use tokio::time::{Instant, timeout_at};

use super::{ProviderError, ProviderObservation, ProviderResult};

const LIMITS: StreamLimits = StreamLimits {
    max_part_bytes: 1024 * 1024,
    max_total_bytes: 1024 * 1024,
    max_parts: 1,
    max_continuity_bytes: 64 * 1024,
};

pub(super) async fn consume<Fut>(
    model: &dyn Model,
    prompt: &str,
    mut observe: impl FnMut(ProviderObservation) -> Fut + Send,
) -> Result<ProviderResult, ProviderError>
where
    Fut: Future<Output = Result<(), ProviderError>> + Send,
{
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(120))
        .ok_or(ProviderError::Deadline)?;
    let mut request = ModelRequest::new(model.reference().clone(), vec![Message::user(prompt)]);
    request.limits = LIMITS;
    let mut stream = timeout_at(deadline, model.stream(request))
        .await
        .map_err(|_| ProviderError::Deadline)??;
    let mut fold = TextStream::new();
    for _ in 0..16_384 {
        if Instant::now() >= deadline {
            return Err(ProviderError::Deadline);
        }
        let Some(event) = timeout_at(deadline, stream.next())
            .await
            .map_err(|_| ProviderError::Deadline)?
        else {
            return fold.complete();
        };
        if let Some(delta) = fold.push(event?)? {
            observe(delta).await?;
        }
    }
    Err(ProviderError::Limit)
}

/// One provider Finish is mandatory: SDK accumulation alone also accepts
/// partial content. Reject out-of-scope parts rather than losing them silently.
struct TextStream {
    accumulator: StreamAccumulator,
    phase: Phase,
}

enum Phase {
    Receiving,
    Draining,
}

impl TextStream {
    fn new() -> Self {
        Self {
            accumulator: StreamAccumulator::new(LIMITS),
            phase: Phase::Receiving,
        }
    }

    fn push(&mut self, event: StreamEvent) -> Result<Option<ProviderObservation>, ProviderError> {
        let delta = match &event {
            StreamEvent::TextDelta { text, .. } if text.len() > 65_536 => {
                return Err(ProviderError::Limit);
            }
            StreamEvent::TextDelta { text, .. } if !text.is_empty() => {
                Some(ProviderObservation::Text(text.clone()))
            }
            StreamEvent::TextDelta { .. }
            | StreamEvent::TextStart { .. }
            | StreamEvent::ResponseMetadata { .. } => None,
            StreamEvent::Usage(report) => Some(ProviderObservation::Usage(Usage::new(
                report.input_tokens,
                report.output_tokens,
            ))),
            StreamEvent::Finish(_) => {
                if matches!(self.phase, Phase::Draining) {
                    return Err(ProviderError::Incomplete);
                }
                self.phase = Phase::Draining;
                None
            }
            _ => return Err(ProviderError::Unsupported),
        };
        self.accumulator.apply(event)?;
        Ok(delta)
    }

    fn complete(self) -> Result<ProviderResult, ProviderError> {
        let answer = self.accumulator.finish()?;
        let finish = answer.finish_reason.ok_or(ProviderError::Incomplete)?;
        if matches!(finish, norte::FinishReason::Stop)
            && !answer
                .parts
                .iter()
                .any(|part| matches!(part, norte::Part::Text(content) if !content.text.is_empty()))
        {
            return Err(ProviderError::Incomplete);
        }
        Ok(ProviderResult {
            finish,
            usage: Usage::new(answer.usage.input_tokens, answer.usage.output_tokens),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{ProviderError, ProviderObservation, TextStream};
    use norte::{FinishReason, StreamEvent, Usage};

    #[test]
    fn eof_is_not_finish() {
        let mut stream = TextStream::new();
        let text = stream.push(StreamEvent::TextDelta {
            index: 0,
            text: "partial".to_owned(),
        });
        assert!(matches!(text, Ok(Some(ProviderObservation::Text(delta))) if delta == "partial"));
        assert!(matches!(stream.complete(), Err(ProviderError::Incomplete)));
    }

    #[test]
    fn finish_drains_usage_without_adding_cumulative_reports() -> Result<(), ProviderError> {
        let mut stream = TextStream::new();
        stream.push(StreamEvent::TextDelta {
            index: 1,
            text: "ok".to_owned(),
        })?;
        stream.push(StreamEvent::Finish(FinishReason::Stop))?;
        for tokens in [2, 5] {
            let mut usage = Usage::default();
            usage.output_tokens = Some(tokens);
            let observed = stream.push(StreamEvent::Usage(usage))?;
            assert!(
                matches!(observed, Some(ProviderObservation::Usage(snapshot))
                if snapshot.output() == Some(tokens))
            );
        }
        let result = stream.complete()?;
        assert_eq!(result.usage.output(), Some(5));
        assert_eq!(result.usage.input(), None);
        Ok(())
    }

    #[test]
    fn usage_survives_an_incomplete_response() -> Result<(), ProviderError> {
        let mut stream = TextStream::new();
        let mut usage = Usage::default();
        usage.input_tokens = Some(21);
        let report = stream.push(StreamEvent::Usage(usage))?;
        assert!(matches!(stream.complete(), Err(ProviderError::Incomplete)));
        assert!(matches!(report, Some(ProviderObservation::Usage(snapshot))
            if snapshot.input() == Some(21) && snapshot.output().is_none()));
        Ok(())
    }

    #[test]
    fn repeated_finish_and_post_finish_content_fail() -> Result<(), ProviderError> {
        let mut stream = TextStream::new();
        stream.push(StreamEvent::Finish(FinishReason::Stop))?;
        assert!(
            stream
                .push(StreamEvent::Finish(FinishReason::Stop))
                .is_err()
        );
        assert!(
            stream
                .push(StreamEvent::TextDelta {
                    index: 0,
                    text: "late".to_owned()
                })
                .is_err()
        );
        Ok(())
    }
}
