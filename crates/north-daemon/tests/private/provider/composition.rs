//! Private North-to-SDK composition unit tests.

use super::*;

#[test]
fn adapters_declare_the_quirks_they_implement() {
    assert!(Adapter::Chat.supports(&Quirk::MaxTokensField(MaxTokensField::MaxTokens)));
    assert!(!Adapter::Responses.supports(&Quirk::MaxTokensField(MaxTokensField::MaxTokens)));
}
