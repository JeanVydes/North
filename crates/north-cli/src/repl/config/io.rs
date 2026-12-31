//! Strict loading (with `serde_ignored`) and atomic permission-preserving writes for `repl.toml`.

use super::theme::resolve_theme;
use super::types::{CONFIG_VERSION, ConfigError, ReplConfig};
use serde::Deserialize;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

/// Loaded REPL configuration alongside any ignored unknown keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigLoadResult {
    /// Validated configuration (defaults if the file does not exist).
    pub config: ReplConfig,
    /// Unknown dotted key paths reported by `serde_ignored`.
    pub warnings: Vec<String>,
}

const FORBIDDEN_SECRET_KEYS: [&str; 5] = [
    "server.bearer",
    "server.bearer_token",
    "server.api_key",
    "token",
    "bearer_token",
];

fn valid_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b'_' | b'a'..=b'z' | b'A'..=b'Z'))
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Validates a loaded or mutated [`ReplConfig`] without touching the filesystem.
///
/// # Errors
/// Returns [`ConfigError`] for unsupported versions, invalid `auth_env`, invalid
/// server URL, or unknown/malformed theme definitions.
pub fn validate_config(config: &ReplConfig) -> Result<(), ConfigError> {
    if config.version != CONFIG_VERSION {
        return Err(ConfigError::UnsupportedVersion {
            found: config.version,
        });
    }
    if let Some(env_name) = &config.server.auth_env
        && !valid_env_name(env_name)
    {
        return Err(ConfigError::InvalidAuthEnv {
            name: env_name.clone(),
        });
    }
    if let Some(token) = &config.server.token
        && (token.is_empty() || token.len() > 256 || !token.bytes().all(|b| b.is_ascii_graphic()))
    {
        return Err(ConfigError::InvalidToken);
    }
    if let Some(url) = &config.server.url {
        let ok = (url.starts_with("http://") || url.starts_with("https://"))
            && url.len() > "http://a".len()
            && !url.chars().any(char::is_whitespace);
        if !ok {
            return Err(ConfigError::InvalidUrl { url: url.clone() });
        }
    }
    let _ = resolve_theme(&config.ui, &config.ui.theme)?;
    Ok(())
}

#[derive(Deserialize)]
struct VersionProbe {
    version: Option<u32>,
}

/// Loads `repl.toml` from `path`, returning defaults when absent.
///
/// Rejects forbidden legacy secret fields (`server.bearer`, `server.bearer_token`,
/// `server.api_key`, `token`, `bearer_token`) while permitting `server.token` as an
/// explicit fallback credential, and surfaces unknown keys via `warnings` using
/// `serde_ignored`.
///
/// # Errors
/// Returns [`ConfigError`] on I/O, TOML syntax, forbidden secrets, or validation errors.
pub fn load_config(path: &Path) -> Result<ConfigLoadResult, ConfigError> {
    if !path.exists() {
        return Ok(ConfigLoadResult {
            config: ReplConfig::default(),
            warnings: Vec::new(),
        });
    }
    let text = fs::read_to_string(path)?;
    let de = toml::de::Deserializer::parse(&text)?;
    let mut warnings = Vec::new();
    let config: ReplConfig = serde_ignored::deserialize(de, |ignored| {
        warnings.push(ignored.to_string());
    })?;
    for key in &warnings {
        if FORBIDDEN_SECRET_KEYS
            .iter()
            .any(|bad| key.eq_ignore_ascii_case(bad))
        {
            return Err(ConfigError::ForbiddenSecret { key: key.clone() });
        }
    }
    if let Ok(probe) = toml::from_str::<VersionProbe>(&text)
        && let Some(version) = probe.version
        && version != CONFIG_VERSION
    {
        return Err(ConfigError::UnsupportedVersion { found: version });
    }
    validate_config(&config)?;
    Ok(ConfigLoadResult { config, warnings })
}

/// Atomically writes `config` to `path`, creating parent directories as needed.
///
/// Uses `0o600` on Unix for new files and preserves existing permissions when
/// replacing an existing file.
///
/// # Errors
/// Returns [`ConfigError`] on validation, serialization, or filesystem errors.
pub fn save_config(path: &Path, config: &ReplConfig) -> Result<(), ConfigError> {
    validate_config(config)?;
    let encoded = toml::to_string_pretty(config)?;
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let existing_mode = existing_unix_mode(path);
    let stamp = jiff::Timestamp::now().as_nanosecond();
    let tmp = parent.join(format!(".repl.toml.tmp.{}.{stamp}", std::process::id()));
    let write_res = write_temp_file(&tmp, encoded.as_bytes(), existing_mode);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(ConfigError::Io(err));
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(ConfigError::Io(err));
    }
    Ok(())
}

#[cfg(unix)]
fn existing_unix_mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).map_or(0o600, |meta| meta.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn existing_unix_mode(_path: &Path) -> u32 {
    0
}

fn write_temp_file(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
