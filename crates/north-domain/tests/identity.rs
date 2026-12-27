//! Domain identity, identifier grammars, support predicates and
//! resource-reference extraction oracles.

use norte_core::ToolResultPart;
use north_domain::{
    CallId, CapabilitySet, Domain, ExtensionName, ExtensionPart, ExtensionResourceRef, Message,
    NorthAgentId, NorthDomain, NorthInteractionAnswer, NorthInteractionRequest, NorthMessageId,
    NorthSessionTarget, Part, ResourceId, ResourceRef, Role, TextPart, ToolCallPart, ToolName,
};

type Check<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[test]
fn identity_is_north_domain_version_2() -> Check {
    let identity = NorthDomain::identity()?;
    assert_eq!(identity.name.as_str(), "north.domain");
    assert_eq!(identity.version.as_str(), "2");
    Ok(())
}

#[test]
fn agent_ids_follow_the_canonical_agents_grammar() {
    for valid in ["north", "a", "0", "build-agent_1.2"] {
        assert!(NorthAgentId::new(valid).is_ok(), "{valid}");
    }
    for invalid in ["", "North", "-north", "north agent", "nörth", "a/b", "x\t"] {
        assert!(NorthAgentId::new(invalid).is_err(), "{invalid:?}");
    }
    assert!(NorthAgentId::new("x".repeat(129)).is_err());
    // Generated identities satisfy their own grammar.
    let generated = NorthAgentId::generate();
    assert!(NorthAgentId::new(generated.as_str()).is_ok());
}

#[test]
fn message_ids_reject_controls_and_accept_generated() {
    assert!(NorthMessageId::new("abc-123").is_ok());
    for invalid in ["", "a b", "a\nb", "a\u{0}b", "a\u{7f}b"] {
        assert!(NorthMessageId::new(invalid).is_err(), "{invalid:?}");
    }
    let generated = NorthMessageId::generate();
    assert!(NorthMessageId::new(generated.as_str()).is_ok());
}

fn extension_part(namespace: &str) -> Part {
    Part::Extension(ExtensionPart {
        namespace: namespace.to_owned(),
        data: serde_json::from_str::<_>("null").unwrap_or_default(),
    })
}

#[test]
fn support_predicates_require_negotiated_extension_offers() -> Check {
    let mut negotiated = CapabilitySet::new();
    let text = Part::Text(TextPart::new("hi"));
    assert!(NorthDomain::content_part_supported(&text, &negotiated));
    let extension = extension_part("north.selection");
    assert!(!NorthDomain::content_part_supported(
        &extension,
        &negotiated
    ));
    negotiated.insert_extension(ExtensionName::new("north.selection")?);
    assert!(NorthDomain::content_part_supported(&extension, &negotiated));

    // Nested extension content inside a tool result is gated likewise.
    let nested = Part::ToolResult(ToolResultPart {
        call_id: CallId::new(),
        parts: vec![extension_part("north.other")],
        structured: None,
        is_error: false,
    });
    assert!(!NorthDomain::content_part_supported(&nested, &negotiated));

    let message = Message::new(Role::User, vec![extension_part("north.other")]);
    assert!(!NorthDomain::message_supported(&message, &negotiated));
    let request = NorthInteractionRequest::Input(Message::user("prompt"));
    assert!(NorthDomain::interaction_request_supported(
        &request,
        &negotiated
    ));
    let answer = NorthInteractionAnswer::Input(message);
    assert!(!NorthDomain::interaction_answer_supported(
        &answer,
        &negotiated
    ));
    Ok(())
}

#[test]
fn native_parts_carry_no_resource_references() -> Check {
    let message = Message::new(
        Role::Assistant,
        vec![
            Part::Text(TextPart::new("hi")),
            Part::ToolCall(ToolCallPart {
                call_id: CallId::new(),
                name: ToolName::new("calc")?,
                arguments: serde_json::from_str::<_>("{}")?,
                continuity: None,
            }),
            extension_part("north.selection"),
        ],
    );
    assert_eq!(NorthDomain::message_resource_references(&message).len(), 0);
    assert_eq!(
        NorthDomain::content_resource_references(&message.parts).len(),
        0
    );
    assert_eq!(
        NorthDomain::interaction_answer_resource_references(&NorthInteractionAnswer::Input(
            message
        ))
        .len(),
        0
    );
    Ok(())
}

#[test]
fn extension_session_targets_use_the_raep_extension_path() -> Check {
    let reference = ExtensionResourceRef {
        kind: ExtensionName::new("north.test")?,
        id: ResourceId::new("resource-1")?,
    };
    let target = NorthSessionTarget::Extension(reference.clone());
    assert_eq!(
        NorthDomain::session_target_resource(&target),
        ResourceRef::Extension(reference)
    );
    Ok(())
}
