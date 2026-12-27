//! Contract identity, serde shape and derived schema of conversation wire DTOs.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "schema test inspects the generated JSON schema through untyped values"
)]
use north_conversations::contract::{
    CREATE_NAME, CREATE_VERSION, CreateConversationInput, CreateConversationOutput, DELETE_NAME,
    DELETE_VERSION, FORK_NAME, FORK_VERSION, GET_NAME, GET_VERSION, LIST_NAME, LIST_VERSION,
    READ_NAME, READ_VERSION, RENAME_NAME, RENAME_VERSION, RESOLVE_NAME, RESOLVE_VERSION,
    REVERT_NAME, REVERT_VERSION, ReadConversationInput, create_input_schema, create_output_schema,
    delete_input_schema, delete_output_schema, fork_input_schema, fork_output_schema,
    get_input_schema, get_output_schema, list_input_schema, list_output_schema, read_input_schema,
    read_output_schema, rename_input_schema, rename_output_schema, resolve_input_schema,
    resolve_output_schema, revert_input_schema, revert_output_schema,
};
use serde_json::Value;

#[test]
fn conversations_contract_identity_and_schema() -> Result<(), Box<dyn std::error::Error>> {
    let identities = [
        (CREATE_NAME, CREATE_VERSION, "north.conversations.create"),
        (LIST_NAME, LIST_VERSION, "north.conversations.list"),
        (GET_NAME, GET_VERSION, "north.conversations.get"),
        (READ_NAME, READ_VERSION, "north.conversations.read"),
        (RESOLVE_NAME, RESOLVE_VERSION, "north.conversations.resolve"),
        (RENAME_NAME, RENAME_VERSION, "north.conversations.rename"),
        (FORK_NAME, FORK_VERSION, "north.conversations.fork"),
        (REVERT_NAME, REVERT_VERSION, "north.conversations.revert"),
        (DELETE_NAME, DELETE_VERSION, "north.conversations.delete"),
    ];
    for (name, version, expected) in identities {
        assert_eq!(name, expected);
        assert_eq!(version, "0.1.0");
    }
    let input: CreateConversationInput = serde_json::from_str(r#"{"name":"demo"}"#)?;
    assert_eq!(input.name, "demo");
    let output = CreateConversationOutput {
        conversation: "c".into(),
        name: "demo".into(),
    };
    assert!(serde_json::to_string(&output)?.contains("demo"));
    let _: ReadConversationInput = serde_json::from_str(r#"{"conversation":"c"}"#)?;
    for schema in [
        serde_json::to_string(&create_input_schema())?,
        serde_json::to_string(&create_output_schema())?,
        serde_json::to_string(&list_input_schema())?,
        serde_json::to_string(&list_output_schema())?,
        serde_json::to_string(&get_input_schema())?,
        serde_json::to_string(&get_output_schema())?,
        serde_json::to_string(&read_input_schema())?,
        serde_json::to_string(&read_output_schema())?,
        serde_json::to_string(&resolve_input_schema())?,
        serde_json::to_string(&resolve_output_schema())?,
        serde_json::to_string(&rename_input_schema())?,
        serde_json::to_string(&rename_output_schema())?,
        serde_json::to_string(&fork_input_schema())?,
        serde_json::to_string(&fork_output_schema())?,
        serde_json::to_string(&revert_input_schema())?,
        serde_json::to_string(&revert_output_schema())?,
        serde_json::to_string(&delete_input_schema())?,
        serde_json::to_string(&delete_output_schema())?,
    ] {
        assert!(schema.contains("\"type\":\"object\""), "{schema}");
    }
    // The read output schema exposes native message content as a JSON object
    // rather than a reduced text projection.
    let read = serde_json::to_value(read_output_schema())?;
    let entry = read
        .pointer("/$defs/EntryWire/properties/message")
        .unwrap_or(&Value::Null);
    assert_eq!(entry.get("type"), Some(&Value::String("object".into())));
    Ok(())
}
