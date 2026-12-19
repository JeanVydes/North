use super::startup;

// Real daemon admission before any provider request. The model service is a
// nonblocking sentinel: no startup variant should establish a connection.

use std::{
    error::Error,
    fs,
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::Command,
};

use icr::{Registry, ledger::RegistrySchemaVersion, publication};
use norte::Digest;
use serde::Deserialize;

/// Locate the real, locked ICR checkout through Cargo, not a sibling project,
/// an invented catalog, a user workstation path, or a network fetch.
pub(crate) fn registry_path() -> Result<PathBuf, Box<dyn Error>> {
    #[derive(Deserialize)]
    struct Metadata {
        packages: Vec<Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        name: String,
        manifest_path: PathBuf,
    }
    let rust = Command::new("rustc").arg("-vV").output()?;
    let version = String::from_utf8(rust.stdout)?;
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .ok_or("missing host")?;
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--frozen",
            "--filter-platform",
            host,
        ])
        .output()?;
    if !output.status.success() {
        return Err("locked dependency metadata not available".into());
    }
    let metadata: Metadata = serde_json::from_slice(&output.stdout)?;
    let package = metadata
        .packages
        .into_iter()
        .find(|p| p.name == "icr")
        .ok_or("missing ICR")?;
    let repository = package
        .manifest_path
        .ancestors()
        .nth(3)
        .ok_or("invalid ICR layout")?;
    Ok(repository.join("registry"))
}

pub(crate) fn launch(config: &Path) -> Result<(super::startup::Running, String), Box<dyn Error>> {
    startup::launch(
        Command::new(env!("CARGO_BIN_EXE_northd"))
            .arg("--config")
            .arg(config)
            .env(
                "NORTH_DAEMON_TOKEN",
                "north-fixture-only-control-secret-00001",
            )
            .env("OPENAI_API_KEY", "local-fixture-only")
            .env("SECOND_API_KEY", "local-fixture-only")
            .env("SUBQ_API_KEY", "local-fixture-only")
            .env("PRIVATE_API_KEY", "local-fixture-only")
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1"),
    )
}

/// One composition request. Defaults describe an admissible `OpenAI` `Chat` binding
/// whose egress is relocated to the loopback sentinel.
pub(crate) struct Intent<'a> {
    pub(crate) offering: &'a str,
    pub(crate) surface: &'a str,
    pub(crate) mode: &'a str,
    pub(crate) validity: (&'a str, &'a str),
    pub(crate) deployment: &'a str,
    pub(crate) service: &'a str,
    pub(crate) auth: &'a str,
    pub(crate) credential: &'a str,
}

impl Default for Intent<'_> {
    fn default() -> Self {
        Self {
            offering: "openai/gpt-6.3-astra",
            surface: "openai/chat-completions",
            mode: "stream",
            validity: ("2020-01-01T00:00:00Z", "2030-01-01T00:00:00Z"),
            deployment: "upstream",
            service: "https://api.openai.com/v1",
            auth: r#"{ scheme = "bearer" }"#,
            credential: "OPENAI_API_KEY",
        }
    }
}

pub(crate) struct Profile<'a> {
    pub(crate) directory: &'a Path,
    pub(crate) registry: &'a Path,
    pub(crate) digest: Digest,
    pub(crate) endpoint: SocketAddr,
}

impl Profile<'_> {
    pub(crate) fn start(
        &self,
        listener: SocketAddr,
        intent: &Intent<'_>,
    ) -> Result<(super::startup::Running, String), Box<dyn Error>> {
        let config = self.directory.join("config.toml");
        let database = serde_json::to_string(&self.directory.join("north.sqlite"))?;
        let registry = serde_json::to_string(self.registry)?;
        let digest = serde_json::to_string(&self.digest)?;
        let offering = serde_json::to_string(intent.offering)?;
        let surface = serde_json::to_string(intent.surface)?;
        let mode = serde_json::to_string(intent.mode)?;
        let deployment = serde_json::to_string(intent.deployment)?;
        let service = serde_json::to_string(intent.service)?;
        let credential = serde_json::to_string(intent.credential)?;
        let auth = intent.auth;
        let (start, end) = intent.validity;
        let endpoint = self.endpoint;
        // Deliberately author the user's configuration independently of daemon DTOs.
        fs::write(
            &config,
            format!(
                r#"
[daemon]
listen = "{listener}"
principal = "test-owner"
scope = "test"
[daemon.text]
binding = "text"
[daemon.text.descriptor]
id = "north"
name = "North"
description = "Single text inference"
resources = []
[supervisor]
parallelism = 1
recovery_bound = 8
[provider]
registry = {{ path = {registry}, digest = {digest} }}
activation_limit = 4
[provider.deployments.upstream]
service = {service}
proxy = "http://{endpoint}/v1"
authority = "test"
authentication = {auth}
credential_env = {credential}
[provider.bindings.text]
offering = {offering}
surface = {surface}
deployment = {deployment}
conditions = {{ execution = [{{ mode = {mode} }}], validity = {{ start = "{start}", end = "{end}" }} }}
[storage]
backend = "sqlite"
path = {database}
"#
            ),
        )?;
        launch(&config)
    }

    pub(crate) fn refused(&self, intent: &Intent<'_>, reason: &str) -> Result<(), Box<dyn Error>> {
        // A premature bind would fail with address-in-use, not the composition category.
        let occupied = TcpListener::bind("127.0.0.1:0")?;
        let (mut daemon, first) = self.start(occupied.local_addr()?, intent)?;
        assert!(first.contains(reason), "expected {reason}: {first}");
        assert!(!self.directory.join("north.sqlite").exists());
        daemon.wait_failed()
    }
}

pub(crate) fn private_directory() -> Result<(tempfile::TempDir, PathBuf), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(std::env::var_os("HOME").ok_or("private home required")?)?;
    let directory = temp.path().canonicalize()?;
    Ok((temp, directory))
}

pub(crate) fn locked_dataset() -> Result<(String, String), Box<dyn Error>> {
    let registry = registry_path()?;
    let data = Registry::load(&registry)?;
    let version = RegistrySchemaVersion::new(RegistrySchemaVersion::CURRENT)?;
    let digest = publication::generate(&data, version, None)?
        .manifest
        .dataset_digest;
    Ok((
        serde_json::to_string(&registry)?,
        serde_json::to_string(&digest)?,
    ))
}

/// Writes the shared document selecting `binding` and returns its path.
pub(crate) fn select(
    document: &str,
    directory: &Path,
    binding: &str,
) -> Result<PathBuf, Box<dyn Error>> {
    let settings = directory.join(format!("{binding}.toml"));
    fs::write(
        &settings,
        document.replace("binding = \"chat\"", &format!("binding = \"{binding}\"")),
    )?;
    Ok(settings)
}
