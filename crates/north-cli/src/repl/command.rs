//! Typed slash commands, completion, live suggestions, and action descriptors.

mod actions;
mod completion;
mod files;
mod parser;

pub use actions::{CommandCatalogItem, command_items};
pub use completion::{
    Suggestion, complete_command, suggest_arguments, suggest_arguments_with_conversations,
};
pub use files::{active_at_mention, suggest_workspace_files};
pub use parser::{CommandParseError, SlashCommand, parse_slash_command};
