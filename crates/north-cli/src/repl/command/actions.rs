//! Static metadata for the 11 official REPL slash commands.
//!
//! Explicitly excludes `/fork` and `/rewind` (not supported by this contract).

/// One slash command descriptor used by `/help`, autocomplete, and command palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandCatalogItem {
    /// Canonical slash command name (with leading `/`).
    pub name: &'static str,
    /// Brief argument syntax hint.
    pub usage: &'static str,
    /// Concise description shown in help and palette overlays.
    pub summary: &'static str,
}

/// Canonical ordered list of supported REPL slash commands.
#[must_use]
pub const fn command_items() -> &'static [CommandCatalogItem] {
    &[
        CommandCatalogItem {
            name: "/session",
            usage: "/session [new | <session-id>]",
            summary: "Show, create, or switch the active session",
        },
        CommandCatalogItem {
            name: "/sessions",
            usage: "/sessions",
            summary: "Open the interactive session switcher",
        },
        CommandCatalogItem {
            name: "/agent",
            usage: "/agent [<id>]",
            summary: "Show or override the effective agent",
        },
        CommandCatalogItem {
            name: "/model",
            usage: "/model [<provider/model|alias>]",
            summary: "Show or override the effective model",
        },
        CommandCatalogItem {
            name: "/effort",
            usage: "/effort [<auto|off|minimal|low|medium|high|xhigh|max|budget:N>]",
            summary: "Show or override reasoning effort",
        },
        CommandCatalogItem {
            name: "/delivery",
            usage: "/delivery [<steer|queue|interrupt>]",
            summary: "Show or set streaming delivery policy",
        },
        CommandCatalogItem {
            name: "/compact",
            usage: "/compact",
            summary: "Trigger conversation compaction on the host",
        },
        CommandCatalogItem {
            name: "/attach",
            usage: "/attach <path>",
            summary: "Stage an image or PDF attachment for the next prompt",
        },
        CommandCatalogItem {
            name: "/diff",
            usage: "/diff [latest|close]",
            summary: "Toggle the diff overlay for file edits",
        },
        CommandCatalogItem {
            name: "/copy",
            usage: "/copy",
            summary: "Copy the latest assistant response via OSC 52",
        },
        CommandCatalogItem {
            name: "/theme",
            usage: "/theme [<dark|light|bone|amoled|custom>]",
            summary: "Show or switch the active visual theme",
        },
        CommandCatalogItem {
            name: "/clear",
            usage: "/clear",
            summary: "Clear the local transcript viewport (keeps host history)",
        },
        CommandCatalogItem {
            name: "/help",
            usage: "/help",
            summary: "Show slash commands and keybindings",
        },
        CommandCatalogItem {
            name: "/exit",
            usage: "/exit",
            summary: "Exit the REPL cleanly",
        },
    ]
}
