//! Versioned schema types for North's interactive REPL configuration (`repl.toml`).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

/// Current supported `repl.toml` schema version.
pub const CONFIG_VERSION: u32 = 1;

/// Configuration validation and I/O errors.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// Unsupported configuration schema version.
    #[error("unsupported repl.toml version {found}; expected {CONFIG_VERSION}")]
    UnsupportedVersion {
        /// Version integer found in the file.
        found: u32,
    },
    /// Unsupported raw credential key in `repl.toml`.
    #[error(
        "unsupported raw credential key ('{key}') in repl.toml; use server.auth_env or fallback server.token"
    )]
    ForbiddenSecret {
        /// Forbidden field path detected during parsing.
        key: String,
    },
    /// Invalid fallback token value in `server.token`.
    #[error("invalid server.token in repl.toml (expected 1..=256 visible ASCII bytes)")]
    InvalidToken,
    /// Invalid environment variable name in `server.auth_env`.
    #[error("invalid server.auth_env environment variable name: '{name}'")]
    InvalidAuthEnv {
        /// Invalid environment variable name.
        name: String,
    },
    /// Invalid server URL in `server.url`.
    #[error("invalid server.url: '{url}'")]
    InvalidUrl {
        /// Invalid URL string.
        url: String,
    },
    /// Invalid custom hex color value.
    #[error("invalid theme color '{value}' (expected #RRGGBB)")]
    InvalidColor {
        /// Rejected color string.
        value: String,
    },
    /// Unknown theme name selected.
    #[error("unknown theme '{name}'")]
    UnknownTheme {
        /// Requested theme name.
        name: String,
    },
    /// Could not determine XDG config directory.
    #[error("unable to resolve XDG config directory for repl.toml")]
    MissingConfigDir,
    /// TOML decode error.
    #[error("failed to parse repl.toml: {0}")]
    Parse(#[from] toml::de::Error),
    /// TOML encode error.
    #[error("failed to serialize repl.toml: {0}")]
    Serialize(#[from] toml::ser::Error),
    /// Filesystem I/O error.
    #[error("repl.toml I/O failed: {0}")]
    Io(#[from] std::io::Error),
}

/// Top-level `repl.toml` configuration (schema `version = 1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplConfig {
    /// Schema version (must equal [`CONFIG_VERSION`]).
    #[serde(default = "default_version")]
    pub version: u32,
    /// North daemon endpoint and credential env var name.
    #[serde(default)]
    pub server: ServerConfig,
    /// Default session/conversation preferences.
    #[serde(default)]
    pub session: SessionConfig,
    /// Default agent/model selection (provider and model kept independent).
    #[serde(default)]
    pub model: ModelConfig,
    /// Default reasoning effort or token budget.
    #[serde(default)]
    pub reasoning: ReasoningConfig,
    /// Theme, motion, and display settings.
    #[serde(default)]
    pub ui: UiConfig,
}

const fn default_version() -> u32 {
    CONFIG_VERSION
}

impl Default for ReplConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            server: ServerConfig::default(),
            session: SessionConfig::default(),
            model: ModelConfig::default(),
            reasoning: ReasoningConfig::default(),
            ui: UiConfig::default(),
        }
    }
}

/// Remote North daemon connection preferences (prefer `auth_env`; `token` is fallback only).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerConfig {
    /// HTTP(S) origin of the North daemon, e.g. `http://127.0.0.1:8080`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Environment variable holding the bearer token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_env: Option<String>,
    /// Optional fallback bearer token used only when no CLI `--token-env` or env var is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

impl std::fmt::Debug for ServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerConfig")
            .field("url", &self.url)
            .field("auth_env", &self.auth_env)
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Session and agent defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionConfig {
    /// Optional default session ID to reattach on startup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_session: Option<String>,
    /// Optional default conversation ID to reopen on startup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_conversation: Option<String>,
    /// Optional default agent ID (never silently picks first in list).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_agent: Option<String>,
}

/// Model defaults preserving independent provider and model identities.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelConfig {
    /// Optional installation binding alias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_binding: Option<String>,
    /// Optional native provider identity (kept separate from model).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_provider: Option<String>,
    /// Optional native model identity (kept separate from provider).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
}

/// Default reasoning configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasoningConfig {
    /// Default effort expression (`auto`, `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`, or `budget:<N>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
}

/// Visual theme and accessibility settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiConfig {
    /// Active theme name (`dark`, `light`, `bone`, `amoled`, or a key in `themes`).
    #[serde(default = "default_theme_name")]
    pub theme: String,
    /// Disable non-essential animations and spinners.
    #[serde(default)]
    pub reduced_motion: bool,
    /// Custom theme overrides keyed by theme name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub themes: BTreeMap<String, ThemeOverrides>,
}

fn default_theme_name() -> String {
    "dark".to_owned()
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: default_theme_name(),
            reduced_motion: false,
            themes: BTreeMap::new(),
        }
    }
}

/// Partial hex-color palette overrides layered over the dark base theme.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeOverrides {
    /// Window background color (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Default text color (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground: Option<String>,
    /// Primary brand color (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<String>,
    /// Secondary surface color (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary: Option<String>,
    /// Muted surface/text color (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<String>,
    /// Accent color (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    /// Destructive/error color (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive: Option<String>,
    /// Success color (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success: Option<String>,
    /// Warning color (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Border color (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<String>,
}
