//! Typed slash commands, completion, live suggestions, and action descriptors.

mod actions;
mod completion;
mod parser;

pub use actions::{CommandCatalogItem, command_items};
pub use completion::{Suggestion, complete_command, suggest_arguments};
pub use parser::{CommandParseError, SlashCommand, parse_slash_command};
