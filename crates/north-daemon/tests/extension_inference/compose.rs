//! Effective daemon configuration and synchronization.

use super::support::{NorthSource, R, write};
use north_extension_host::build::BuildProfile;
use north_extension_host::commands::{SyncOptions, SyncOutcome};
use north_extension_host::layout::InstanceRoot;
use north_extension_host::source::{GitRevision, RepositoryUrl};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;

/// The locked ICR registry and its digest.
pub(super) fn locked_registry() -> R<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Meta {
        packages: Vec<Pkg>,
    }
    #[derive(serde::Deserialize)]
    struct Pkg {
        name: String,
        manifest_path: PathBuf,
    }
    let host = String::from_utf8(Command::new("rustc").arg("-vV").output()?.stdout)?
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .ok_or("host")?
        .to_owned();
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--frozen",
            "--filter-platform",
            &host,
        ])
        .output()?;
    if !output.status.success() {
        return Err("metadata failed".into());
    }
    let meta: Meta = serde_json::from_slice(&output.stdout)?;
    let icr = meta
        .packages
        .into_iter()
        .find(|package| package.name == "icr")
        .ok_or("icr")?;
    let path = icr
        .manifest_path
        .ancestors()
        .nth(3)
        .ok_or("icr layout")?
        .join("registry");
    let data = icr::Registry::load(&path)?;
    let digest = icr::publication::generate(
        &data,
        icr::ledger::RegistrySchemaVersion::new(icr::ledger::RegistrySchemaVersion::CURRENT)?,
        None,
    )?
    .manifest
    .dataset_digest;
    Ok((
        serde_json::to_string(&path)?,
        serde_json::to_string(&digest)?,
    ))
}

/// Writes the daemon configuration for one scenario.
#[allow(
    clippy::too_many_arguments,
    reason = "fixture configuration mirrors the TOML sections"
)]
pub(super) fn write_config(
    path: &Path,
    repo: &Path,
    rev: &str,
    witness: std::net::SocketAddr,
    extensions: &[(&str, &str)],
    grants: &[(&str, &[&str])],
) -> R {
    let (registry, digest) = locked_registry()?;
    let mut extension_lines = String::new();
    for (alias, package) in extensions {
        let _ = write!(
            extension_lines,
            "\n[extensions.{alias}]\ngit = \"file://{repo}\"\nrev = \"{rev}\"\npackage = \"{package}\"\n",
            repo = repo.display()
        );
    }
    let mut grant_lines = String::new();
    for (id, bindings) in grants {
        let quoted: Vec<String> = bindings
            .iter()
            .map(|binding| format!("\"{binding}\""))
            .collect();
        let _ = write!(
            grant_lines,
            "\n[extension_grants.\"{id}\"]\nbindings = [{}]\n",
            quoted.join(", ")
        );
    }
    write(
        path,
        &format!(
            r#"[daemon]
listen = "127.0.0.1:0"
principal = "test-owner"
scope = "test"

[supervisor]
parallelism = 4
recovery_bound = 16

[inference]
default_binding = "primary"

[provider]
registry = {{ path = {registry}, digest = {digest} }}
activation_limit = 8

[provider.deployments.upstream]
service = "https://api.openai.com/v1"
proxy = "http://{witness}/v1"
authority = "local-ci"
authentication = {{ scheme = "bearer" }}
credential_env = "OPENAI_API_KEY"

[provider.bindings.primary]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "upstream"
conditions = {{ execution = [{{ mode = "stream" }}], validity = {{ start = "2020-01-01T00:00:00Z", end = "2030-01-01T00:00:00Z" }} }}

[provider.bindings.duplicate]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "upstream"
conditions = {{ execution = [{{ mode = "stream" }}], validity = {{ start = "2020-01-01T00:00:00Z", end = "2030-01-01T00:00:00Z" }} }}

[provider.bindings.secondary]
offering = "openai/gpt-6.2-astra"
surface = "openai/chat-completions"
deployment = "upstream"
conditions = {{ execution = [{{ mode = "stream" }}], validity = {{ start = "2020-01-01T00:00:00Z", end = "2030-01-01T00:00:00Z" }} }}

[provider.bindings.ungranted]
deployment = "upstream"
declared = {{ provider = "acme/edge", wire = "openai.chat", model = "family/model-c", route = "v1/chat/completions", capabilities = {{ modalities = {{ input = {{ text = {{}} }}, output = ["text"] }} }} }}

[provider.bindings.custom]
deployment = "upstream"
declared = {{ provider = "acme/edge", wire = "openai.chat", model = "family/model-a", route = "v1/chat/completions", capabilities = {{ modalities = {{ input = {{ text = {{}} }}, output = ["text"] }} }} }}

[provider.bindings.custom-responses]
deployment = "upstream"
declared = {{ provider = "acme/edge", wire = "openai.responses", model = "family/model-b", route = "v1/responses", capabilities = {{ modalities = {{ input = {{ text = {{}} }}, output = ["text"] }} }} }}
{grant_lines}{extension_lines}"#
        ),
    )
}

/// Writes a configuration without any provider installation.
pub(super) fn write_config_no_provider(
    path: &Path,
    repo: &Path,
    rev: &str,
    extensions: &[(&str, &str)],
) -> R {
    let mut extension_lines = String::new();
    for (alias, package) in extensions {
        let _ = write!(
            extension_lines,
            "\n[extensions.{alias}]\ngit = \"file://{repo}\"\nrev = \"{rev}\"\npackage = \"{package}\"\n",
            repo = repo.display()
        );
    }
    write(
        path,
        &format!(
            r#"[daemon]
listen = "127.0.0.1:0"
principal = "test-owner"
scope = "test"

[supervisor]
parallelism = 2
recovery_bound = 8
{extension_lines}"#
        ),
    )
}

pub(super) fn sync(config: &Path, north: &NorthSource) -> R<SyncOutcome> {
    let url = format!("file://{}", north.repo.display());
    let mut options = SyncOptions::new(RepositoryUrl::new(&url)?);
    options.north_revision = Some(GitRevision::from_str(&north.rev)?);
    options.profile = BuildProfile::Dev;
    options
        .reserved_services
        .insert(north_extension_host::HostServiceDeclaration::new::<
            north_inference_api::ModelCatalogContract,
        >()?);
    options
        .reserved_services
        .insert(north_extension_host::HostServiceDeclaration::new::<
            north_inference_api::InferenceContract,
        >()?);
    Ok(north_extension_host::sync(config, &options)?)
}

pub(super) fn root(config: &Path) -> R<InstanceRoot> {
    let root = InstanceRoot::for_config(config)?;
    root.ensure_layout()?;
    Ok(root)
}
