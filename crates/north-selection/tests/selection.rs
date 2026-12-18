//! Public binding-alias and shared extension-contract regressions.

use north_selection::{BindingAlias, Selection};
use std::error::Error;

#[test]
fn aliases_are_bounded_and_free_of_whitespace_or_controls() {
    assert!(BindingAlias::new("fast").is_ok());
    assert!(BindingAlias::new("a".repeat(BindingAlias::MAX_BYTES)).is_ok());
    for invalid in [
        String::new(),
        "a".repeat(BindingAlias::MAX_BYTES + 1),
        "with space".into(),
        "line\nbreak".into(),
        "tab\there".into(),
    ] {
        assert!(BindingAlias::new(invalid).is_err());
    }
    let selection: Selection = serde_json::from_str(r#"{"binding":"fast"}"#).expect("selection");
    assert_eq!(selection.binding.as_str(), "fast");
    assert!(serde_json::from_str::<Selection>(r#"{"binding":""}"#).is_err());
}

#[test]
fn selection_uses_the_shared_typed_extension_contract() -> Result<(), Box<dyn Error>> {
    let selection = Selection {
        binding: BindingAlias::new("fast")?,
    };
    let content = selection.extension_content()?;
    assert_eq!(content.name.as_str(), north_selection::EXTENSION);
    let decoded = Selection::from_extension_content(&content)?;
    assert_eq!(decoded.binding.as_str(), "fast");
    Ok(())
}
