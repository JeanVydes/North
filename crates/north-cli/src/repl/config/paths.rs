//! XDG-compliant path resolution for `repl.toml`.

use super::types::ConfigError;
use std::path::{Path, PathBuf};

/// Resolves the `repl.toml` path from an explicit override, `$XDG_CONFIG_HOME`,
/// or `$HOME/.config/north/repl.toml`.
///
/// # Errors
/// Returns [`ConfigError::MissingConfigDir`] when neither `override_path`,
/// `XDG_CONFIG_HOME`, nor `HOME` yields a valid path.
pub fn resolve_config_path(override_path: Option<&Path>) -> Result<PathBuf, ConfigError> {
    if let Some(path) = override_path {
        if path.as_os_str().is_empty() {
            return Err(ConfigError::MissingConfigDir);
        }
        return Ok(path.to_path_buf());
    }
    let xdg = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty());
    let home = std::env::var_os("HOME").filter(|v| !v.is_empty());
    resolve_with_env(xdg.as_deref(), home.as_deref())
}

pub(super) fn resolve_with_env(
    xdg_config_home: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> Result<PathBuf, ConfigError> {
    if let Some(xdg) = xdg_config_home {
        let base = PathBuf::from(xdg);
        if base.is_absolute() {
            return Ok(base.join("north").join("repl.toml"));
        }
    }
    if let Some(home) = home {
        return Ok(PathBuf::from(home)
            .join(".config")
            .join("north")
            .join("repl.toml"));
    }
    Err(ConfigError::MissingConfigDir)
}
