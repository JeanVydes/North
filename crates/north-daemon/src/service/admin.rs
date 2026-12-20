//! `northd extensions` local administration commands.

use north_extension_host::build::BuildProfile;
use north_extension_host::commands::{SyncOptions, SyncOutcome};
use north_extension_host::source::GitRevision;
use std::ffi::OsString;
use std::path::PathBuf;
use std::str::FromStr;

pub(super) enum AdminAction {
    Sync {
        config: PathBuf,
        options: SyncOptions,
    },
    List {
        config: PathBuf,
    },
    Graph {
        config: PathBuf,
    },
}

fn flag_is(value: &OsString, expected: &str) -> bool {
    value.to_str() == Some(expected)
}

fn usage_err() -> Box<dyn std::error::Error> {
    super::USAGE.into()
}

fn next_value<'a>(
    values: &mut impl Iterator<Item = &'a OsString>,
) -> Result<&'a str, Box<dyn std::error::Error>> {
    values
        .next()
        .and_then(|value| value.to_str())
        .ok_or_else(usage_err)
}

/// Parses extension administration arguments without touching configuration.
///
/// # Errors
/// Returns a usage error when the administration arguments are incomplete or unknown.
pub(super) fn parse(args: &[OsString]) -> Result<Option<AdminAction>, Box<dyn std::error::Error>> {
    if !args
        .first()
        .is_some_and(|first| flag_is(first, "extensions"))
    {
        return Ok(None);
    }
    let command = args
        .get(1)
        .and_then(|value| value.to_str())
        .ok_or_else(usage_err)?;
    if !matches!(command, "sync" | "list" | "graph") {
        return Err(usage_err());
    }
    let sync_allowed = command == "sync";
    let mut config: Option<PathBuf> = None;
    let mut north_revision: Option<GitRevision> = None;
    let mut features: Vec<String> = Vec::new();
    let mut profile = BuildProfile::Release;
    let mut values = args.get(2..).unwrap_or_default().iter();
    while let Some(flag_os) = values.next() {
        let flag = flag_os.to_str().ok_or_else(usage_err)?;
        match flag {
            "--config" => {
                if config.is_some() {
                    return Err(usage_err());
                }
                config = Some(PathBuf::from(next_value(&mut values)?));
            }
            "--north-rev" if sync_allowed => {
                north_revision =
                    Some(GitRevision::from_str(next_value(&mut values)?).map_err(|_| usage_err())?);
            }
            "--features" if sync_allowed => {
                let text = next_value(&mut values)?;
                for feature in text.split(',') {
                    if feature.is_empty() {
                        return Err(usage_err());
                    }
                    features.push(feature.to_owned());
                }
            }
            "--profile" if sync_allowed => {
                profile =
                    BuildProfile::from_str(next_value(&mut values)?).map_err(|_| usage_err())?;
            }
            _ => return Err(usage_err()),
        }
    }
    let config = config.ok_or_else(usage_err)?;
    let action = match command {
        "list" => AdminAction::List { config },
        "graph" => AdminAction::Graph { config },
        _ => {
            let mut options = SyncOptions::new(north_extension_host::canonical_north_source()?);
            options.reserved_services =
                crate::inference::reserved_declarations().map_err(|_| usage_err())?;
            options.north_revision = north_revision;
            options.features = features;
            options.profile = profile;
            AdminAction::Sync { config, options }
        }
    };
    Ok(Some(action))
}

/// Runs one administration action and renders its bounded report.
///
/// # Errors
/// Returns a typed host error when the administration action cannot complete.
pub(super) fn run(action: AdminAction) -> Result<String, north_extension_host::HostError> {
    match action {
        AdminAction::Sync { config, options } => {
            match north_extension_host::sync(&config, &options)? {
                SyncOutcome::Built {
                    composition,
                    artifact,
                } => Ok(format!(
                    "northd: extensions synchronized {composition} {}\n",
                    artifact.display()
                )),
                SyncOutcome::Reused { composition } => Ok(format!(
                    "northd: extensions already synchronized {composition}\n"
                )),
                SyncOutcome::NoExtensions => {
                    Ok("northd: extensions synchronized: no enabled extensions\n".to_owned())
                }
            }
        }
        AdminAction::List { config } => Ok(north_extension_host::render_list(
            &north_extension_host::list(&config)?,
        )),
        AdminAction::Graph { config } => {
            let declarations = crate::inference::reserved_declarations().map_err(|_| {
                north_extension_host::HostError::Composition(
                    north_extension_api::CompositionError::InvalidContractId,
                )
            })?;
            let ids: std::collections::BTreeSet<_> = declarations
                .iter()
                .map(|declaration| declaration.id().clone())
                .collect();
            Ok(north_extension_host::render_graph(
                &north_extension_host::graph(&config, &ids)?,
            ))
        }
    }
}
