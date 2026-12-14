//! Stable examples for the one public status contract, independent of provider DTOs.
use super::{Outcome, Snapshot, State, Status, StatusRequest};
use north_runtime::{Change, Cursor, Revision, Usage};

#[test]
fn no_secondary_target_can_be_supplied() {
    assert!(serde_json::from_str::<StatusRequest>("{}").is_ok());
    for invalid in [
        "null",
        r#"{"execution":"another"}"#,
        r#"{"owner":null}"#,
        r#"{"session":1}"#,
        r#"{"include_text":true}"#,
    ] {
        assert!(serde_json::from_str::<StatusRequest>(invalid).is_err());
    }
}

#[test]
fn every_phase_has_an_unambiguous_label_and_no_hidden_details()
-> Result<(), Box<dyn std::error::Error>> {
    let admitted = Snapshot::admitted();
    let (active, _) = admitted.advance(Change::Start)?;
    let (cancelling, _) = active.advance(Change::Cancel)?;
    let settle = |outcome| active.advance(Change::Settle(outcome, Usage::default()));
    for (snapshot, state, revision) in [
        (admitted, "admitted", 0),
        (active, "active", 1),
        (cancelling, "cancelling", 2),
        (settle(Outcome::Completed)?.0, "completed", 2),
        (settle(Outcome::Failed)?.0, "failed", 2),
        (settle(Outcome::Cancelled)?.0, "cancelled", 2),
        (settle(Outcome::Indeterminate)?.0, "indeterminate", 2),
    ] {
        assert_eq!(
            serde_json::to_string(&Status::from(snapshot))?,
            format!(
                r#"{{"state":"{state}","revision":{revision},"input_tokens":null,"output_tokens":null}}"#
            )
        );
    }
    Ok(())
}

#[test]
fn integers_are_not_rounded_and_zero_is_not_missing() -> Result<(), Box<dyn std::error::Error>> {
    let snapshot = Snapshot::restore(
        Revision::new(u64::MAX),
        Cursor::new(u64::MAX),
        State::Terminal(Outcome::Completed),
        Usage::new(Some(0), Some(u64::MAX)),
    )?;
    assert_eq!(
        serde_json::to_string(&Status::from(snapshot))?,
        r#"{"state":"completed","revision":18446744073709551615,"input_tokens":0,"output_tokens":18446744073709551615}"#
    );
    Ok(())
}

#[test]
fn serialized_schema_requires_both_nullable_counts() -> Result<(), Box<dyn std::error::Error>> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ObjectShape {
        required: [String; 4],
        additional_properties: bool,
        properties: UsageProperties,
    }
    #[derive(serde::Deserialize)]
    struct UsageProperties {
        input_tokens: Counter,
        output_tokens: Counter,
    }
    #[derive(serde::Deserialize)]
    struct Counter {
        r#type: [String; 2],
        format: String,
    }

    // Match the serialization direction of OperationRegistry::register.
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<Status>();
    let mut shape: ObjectShape = serde_json::from_slice(&serde_json::to_vec(&schema)?)?;
    assert!(!shape.additional_properties);
    for count in [
        shape.properties.input_tokens,
        shape.properties.output_tokens,
    ] {
        assert_eq!(count.r#type, ["integer", "null"]);
        assert_eq!(count.format, "uint64");
    }
    shape.required.sort_unstable();
    assert_eq!(
        shape.required,
        ["input_tokens", "output_tokens", "revision", "state"]
    );
    Ok(())
}
