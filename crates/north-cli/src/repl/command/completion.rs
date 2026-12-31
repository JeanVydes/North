//! Deterministic prefix completion and live argument suggestions for slash commands.

use super::actions::command_items;
use crate::repl::config::{UiConfig, theme_suggestions};
use crate::repl::precedence::{CatalogBinding, CatalogSnapshot};

/// One ranked completion or argument suggestion entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// Text inserted when accepted.
    pub value: String,
    /// Brief right-aligned detail.
    pub detail: String,
}

/// Returns command-name completions for a slash-prefixed token.
#[must_use]
pub fn complete_command(prefix: &str) -> Vec<Suggestion> {
    let trimmed = prefix.trim_start();
    if !trimmed.starts_with('/') {
        return Vec::new();
    }
    let needle = trimmed.to_ascii_lowercase();
    let mut out = Vec::new();
    for item in command_items() {
        if item.name.starts_with(&needle) {
            out.push(Suggestion {
                value: item.name.to_owned(),
                detail: item.summary.to_owned(),
            });
        }
    }
    if "/session new".starts_with(&needle) && needle.starts_with("/session ") {
        out.push(Suggestion {
            value: "/session new".to_owned(),
            detail: "Start a new conversation".to_owned(),
        });
    }
    out
}

/// Returns contextual argument suggestions for the current slash-command buffer.
#[must_use]
pub fn suggest_arguments(
    input: &str,
    catalog: Option<&CatalogSnapshot>,
    active_binding: Option<&CatalogBinding>,
    ui: &UiConfig,
    known_sessions: &[String],
) -> Vec<Suggestion> {
    let trimmed = input.trim_start();
    let Some((cmd, arg_prefix)) = trimmed.split_once(char::is_whitespace) else {
        return complete_command(trimmed);
    };
    let needle = arg_prefix.trim_start().to_ascii_lowercase();
    match cmd.to_ascii_lowercase().as_str() {
        "/agent" => catalog.map_or_else(Vec::new, |snap| {
            snap.agents
                .iter()
                .filter(|a| a.id.to_ascii_lowercase().starts_with(&needle))
                .map(|a| Suggestion {
                    value: format!("/agent {}", a.id),
                    detail: a.name.clone(),
                })
                .collect()
        }),
        "/model" => catalog.map_or_else(Vec::new, |snap| {
            let mut out = Vec::new();
            for binding in &snap.bindings {
                let pair = format!("{}/{}", binding.provider, binding.model);
                if binding.alias.to_ascii_lowercase().starts_with(&needle)
                    || pair.to_ascii_lowercase().starts_with(&needle)
                {
                    out.push(Suggestion {
                        value: format!("/model {pair}"),
                        detail: format!("alias: {}", binding.alias),
                    });
                }
            }
            out
        }),
        "/effort" => {
            let options = active_binding.map_or_else(
                || {
                    vec![
                        "auto".to_owned(),
                        "off".to_owned(),
                        "low".to_owned(),
                        "medium".to_owned(),
                        "high".to_owned(),
                    ]
                },
                |b| b.reasoning.valid_alternatives(),
            );
            options
                .into_iter()
                .filter(|opt| opt.to_ascii_lowercase().starts_with(&needle))
                .map(|opt| Suggestion {
                    value: format!("/effort {opt}"),
                    detail: "reasoning".to_owned(),
                })
                .collect()
        }
        "/theme" => theme_suggestions(ui)
            .into_iter()
            .filter(|name| name.to_ascii_lowercase().starts_with(&needle))
            .map(|name| Suggestion {
                value: format!("/theme {name}"),
                detail: "theme".to_owned(),
            })
            .collect(),
        "/session" => {
            let mut out = Vec::new();
            if "new".starts_with(&needle) {
                out.push(Suggestion {
                    value: "/session new".to_owned(),
                    detail: "create conversation".to_owned(),
                });
            }
            for session in known_sessions {
                if session.to_ascii_lowercase().starts_with(&needle) {
                    out.push(Suggestion {
                        value: format!("/session {session}"),
                        detail: "existing session".to_owned(),
                    });
                }
            }
            out
        }
        "/delivery" => ["steer", "queue", "interrupt"]
            .into_iter()
            .filter(|opt| opt.starts_with(&needle))
            .map(|opt| Suggestion {
                value: format!("/delivery {opt}"),
                detail: "streaming delivery".to_owned(),
            })
            .collect(),
        "/diff" => ["latest", "close"]
            .into_iter()
            .filter(|opt| opt.starts_with(&needle))
            .map(|opt| Suggestion {
                value: format!("/diff {opt}"),
                detail: "diff overlay".to_owned(),
            })
            .collect(),
        _ => Vec::new(),
    }
}
