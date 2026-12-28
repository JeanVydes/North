//! Storage backend TOML variants and local directory permission checks.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use serde::Deserialize;

use super::ConfigError;

#[derive(Deserialize)]
#[serde(tag = "backend", rename_all = "kebab-case", deny_unknown_fields)]
pub(super) enum StorageSettings {
    Memory {},
    PersistentMemory {
        path: PathBuf,
        #[serde(default)]
        journal_path: Option<PathBuf>,
    },
    Sqlite {
        path: PathBuf,
    },
}

impl Default for StorageSettings {
    fn default() -> Self {
        Self::Memory {}
    }
}

pub(crate) enum ResolvedStorage {
    Memory,
    PersistentMemory {
        dir: PathBuf,
        journal_dir: PathBuf,
        explicit_journal: bool,
    },
    #[cfg(feature = "stock-sqlite")]
    Sqlite(PathBuf),
}

pub(super) fn resolve_storage(storage: StorageSettings) -> Result<ResolvedStorage, ConfigError> {
    match storage {
        StorageSettings::Memory {} => Ok(ResolvedStorage::Memory),
        StorageSettings::PersistentMemory { path, journal_path } => {
            let dir = checked_private_dir(&path)?;
            let (journal_dir, explicit_journal) = if let Some(custom) = journal_path {
                let custom = checked_private_dir(&custom)?;
                if custom == dir {
                    return Err(ConfigError::Directory);
                }
                (custom, true)
            } else {
                let default_journal = dir.join("raep-journal");
                if fs::symlink_metadata(&default_journal).is_ok() {
                    check_private_dir(&default_journal)?;
                }
                (default_journal, false)
            };
            Ok(ResolvedStorage::PersistentMemory {
                dir,
                journal_dir,
                explicit_journal,
            })
        }
        StorageSettings::Sqlite { path } => {
            #[cfg(not(feature = "stock-sqlite"))]
            {
                validate_absolute_path(&path)?;
                Err(ConfigError::PersistenceUnavailable)
            }
            #[cfg(feature = "stock-sqlite")]
            {
                Ok(ResolvedStorage::Sqlite(checked_store_path(&path)?))
            }
        }
    }
}

pub(super) fn validate_absolute_path(path: &Path) -> Result<(), ConfigError> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(ConfigError::Directory);
    }
    Ok(())
}

fn check_private_dir(dir: &Path) -> Result<(), ConfigError> {
    if dir.canonicalize().map_err(|_| ConfigError::Io)? != dir {
        return Err(ConfigError::Directory);
    }
    let metadata = fs::symlink_metadata(dir).map_err(|_| ConfigError::Io)?;
    if !metadata.is_dir() {
        return Err(ConfigError::Directory);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(ConfigError::Directory);
        }
    }
    Ok(())
}

fn checked_private_dir(path: &Path) -> Result<PathBuf, ConfigError> {
    validate_absolute_path(path)?;
    check_private_dir(path)?;
    Ok(path.to_path_buf())
}

#[cfg(feature = "stock-sqlite")]
fn checked_store_path(path: &Path) -> Result<PathBuf, ConfigError> {
    validate_absolute_path(path)?;
    let parent = path.parent().ok_or(ConfigError::Directory)?;
    check_private_dir(parent)?;
    Ok(parent.join(path.file_name().ok_or(ConfigError::Directory)?))
}
