//! Typed `repl.toml` configuration, XDG path discovery, theme resolution, and atomic persistence.

mod io;
mod paths;
mod theme;
mod types;

pub use io::{ConfigLoadResult, load_config, save_config};
pub use paths::resolve_config_path;
pub use theme::{ThemeName, resolve_theme, theme_suggestions};
pub use types::{
    CONFIG_VERSION, ConfigError, ModelConfig, ReasoningConfig, ReplConfig, ServerConfig,
    SessionConfig, StreamingDeliveryPolicy, ThemeOverrides, UiConfig,
};
