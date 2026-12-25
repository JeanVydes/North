//! Interaction oracle: challenges and answers carry complete Norte
//! messages, never text reductions, and acceptance is variant-exact.

use north_domain::{
    InteractionChallenge, Message, NorthInteractionAnswer, NorthInteractionRequest, Part, Role,
    TextPart,
};
use raep_types::InteractionRoute;

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn message(text: &str) -> Message {
    Message::new(Role::User, vec![Part::Text(TextPart::new(text))])
}

#[test]
fn input_challenges_carry_complete_messages() -> Check {
    let request = NorthInteractionRequest::Input(message("describe the diagram"));
    assert!(request.accepts(&NorthInteractionAnswer::Input(message("blue circle"))));
    assert!(!request.accepts(&NorthInteractionAnswer::Approval(true)));
    let wire = serde_json::to_string(&request)?;
    let back: NorthInteractionRequest = serde_json::from_str(&wire)?;
    assert_eq!(back, request);
    assert!(wire.contains("describe the diagram"), "{wire}");
    Ok(())
}

#[test]
fn approval_challenges_carry_complete_messages() -> Check {
    let request = NorthInteractionRequest::Approval(message("run the command?"));
    assert_eq!(request.route(), InteractionRoute::Application);
    assert!(request.accepts(&NorthInteractionAnswer::Approval(true)));
    assert!(!request.accepts(&NorthInteractionAnswer::Input(message("x"))));
    let wire = serde_json::to_string(&request)?;
    let back: NorthInteractionRequest = serde_json::from_str(&wire)?;
    assert_eq!(back, request);
    Ok(())
}
