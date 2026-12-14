//! This fixed fixture contains a single execution and one two-fragment message.
//! An unknown sequence, withheld event or partial application is not success.
use super::{Peer, Result, next};
use raep_client::{Delivery, MessageAssembler, Processed};
use raep_types::{
    AttachMode, Attachment, Content, ContentPart, Envelope, Event, ExecutionId, ExecutionLifecycle,
    ExecutionObservation, ExecutionOutcome, Frame, MessageEvent,
};
use std::{collections::VecDeque, num::NonZeroUsize};

fn check_step(sequence: u64, event: &Event) -> Result<()> {
    let expected = match event {
        Event::Execution(observed) => match &observed.observation {
            ExecutionObservation::Lifecycle(ExecutionLifecycle::Admitted) => 1,
            ExecutionObservation::Lifecycle(ExecutionLifecycle::Active) => 2,
            ExecutionObservation::Lifecycle(ExecutionLifecycle::Settled {
                outcome: ExecutionOutcome::Completed { .. },
            }) => 7,
            _ => return Err("unexpected execution progress".into()),
        },
        Event::Message(observed) => match &observed.value {
            MessageEvent::Opened(_) => 3,
            MessageEvent::PartAdded(part) if matches!(&part.part, ContentPart::Text(text) if !text.is_empty()) => {
                4
            }
            MessageEvent::PartDelta(delta) if !delta.text.is_empty() => 5,
            MessageEvent::Closed(_) => 6,
            _ => return Err("unexpected public part".into()),
        },
        _ => return Err("unexpected projection".into()),
    };
    assert_eq!(sequence, expected);
    Ok(())
}

fn record(frame: &Envelope<Event>) -> Result<()> {
    // Compare whole typed records from the same binary. No protocol decoding here.
    let line = format!("{frame:?}");
    if line.len() > 4096 || line.contains(['\r', '\n']) {
        return Err("invalid fixture record".into());
    }
    println!("NORTH_EVENT={line}");
    Ok(())
}

pub(super) async fn apply(
    peer: &mut Peer,
    binding: &Attachment,
    mut execution: Option<ExecutionId>,
    mut early: VecDeque<Processed>,
) -> Result<()> {
    let bound = NonZeroUsize::new(1024).ok_or("invalid assembly limit")?;
    let mut assembler = MessageAssembler::new(binding, None, NonZeroUsize::MIN, bound);
    println!("NORTH_SESSION={}", binding.session);
    for sequence in 1..=7 {
        let item = match early.pop_front() {
            Some(queued) => queued,
            None => next(peer).await?,
        };
        assert_eq!(item.delivery, Delivery::Deliver { sequence });
        let Frame::Event(frame) = &item.frame else {
            return Err("missing observation".into());
        };
        let id = frame.message.execution().ok_or("unbound observation")?;
        assert_eq!(execution.get_or_insert_with(|| id.clone()), id);
        check_step(sequence, &frame.message)?;
        let complete = assembler.apply(&item)?;
        assert_eq!(complete.is_some(), sequence == 6);
        // Only the producer uses the golden value. The fresh reader derives
        // its message from replay, never from a checkpoint or expected text.
        if binding.mode == AttachMode::Controller
            && let Some(message) = complete
        {
            let expected = Content::new(vec![ContentPart::Text("café 🧭".into())])?;
            assert_eq!(message.value.content, expected);
        }
        record(frame)?;
        peer.confirm_processed(&item)?;
    }
    assert!(early.is_empty());
    let position = peer.cursor().ok_or("no applied terminal")?;
    assert_eq!(position.stream, binding.stream);
    assert_eq!(position.sequence.get(), 7);
    if let Some(high) = binding.high_water {
        assert_eq!(position.sequence, high);
    }
    println!(
        "NORTH_BOUNDARY={}:{}",
        position.stream,
        position.sequence.get()
    );
    Ok(())
}
