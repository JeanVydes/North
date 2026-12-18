//! Real daemon admission before any provider request. The model service is a
//! nonblocking sentinel: no startup variant should establish a connection.

#![cfg(all(target_os = "linux", feature = "stock-sqlite"))]

mod startup;
use startup::Running;

use std::{
    error::Error,
    fs, io,
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use icr::{Registry, ledger::RegistrySchemaVersion, publication};
use norte::Digest;
use serde::Deserialize;

/// Locate the real, locked ICR checkout through Cargo, not a sibling project,
/// an invented catalog, a user workstation path, or a network fetch.
fn registry_path() -> Result<PathBuf, Box<dyn Error>> {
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

fn launch(config: &Path) -> Result<(Running, String), Box<dyn Error>> {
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
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1"),
    )
}

/// One composition request. Defaults describe an admissible `OpenAI` `Chat` binding
/// whose egress is relocated to the loopback sentinel.
struct Intent<'a> {
    offering: &'a str,
    surface: &'a str,
    mode: &'a str,
    validity: (&'a str, &'a str),
    deployment: &'a str,
    service: &'a str,
    auth: &'a str,
    credential: &'a str,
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

struct Profile<'a> {
    directory: &'a Path,
    registry: &'a Path,
    digest: Digest,
    endpoint: SocketAddr,
}

impl Profile<'_> {
    fn start(
        &self,
        listener: SocketAddr,
        intent: &Intent<'_>,
    ) -> Result<(Running, String), Box<dyn Error>> {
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

    fn refused(&self, intent: &Intent<'_>, reason: &str) -> Result<(), Box<dyn Error>> {
        // A premature bind would fail with address-in-use, not the composition category.
        let occupied = TcpListener::bind("127.0.0.1:0")?;
        let (mut daemon, first) = self.start(occupied.local_addr()?, intent)?;
        assert!(first.contains(reason), "expected {reason}: {first}");
        assert!(!self.directory.join("north.sqlite").exists());
        daemon.wait_failed()
    }
}

#[test]
fn locked_registry_controls_real_daemon_before_serving() -> Result<(), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(std::env::var_os("HOME").ok_or("private home required")?)?;
    let directory = temp.path().canonicalize()?;
    let upstream = TcpListener::bind("127.0.0.1:0")?;
    upstream.set_nonblocking(true)?;
    let registry = registry_path()?;
    let data = Registry::load(&registry)?;
    let version = RegistrySchemaVersion::new(RegistrySchemaVersion::CURRENT)?;
    let verified = publication::generate(&data, version, None)?
        .manifest
        .dataset_digest;
    println!("locked ICR dataset digest: {verified}");
    let mut profile = Profile {
        directory: &directory,
        registry: &registry,
        digest: Digest::of(b"untrusted revision"),
        endpoint: upstream.local_addr()?,
    };
    profile.refused(
        &Intent::default(),
        "registry digest or schema does not match",
    )?;
    profile.digest = verified;

    let unknown = Intent {
        offering: "openai/absent-model",
        ..Intent::default()
    };
    profile.refused(&unknown, "binding not applicable")?;
    let unary = Intent {
        mode: "unary",
        ..Intent::default()
    };
    profile.refused(&unary, "required capability is unsupported")?;
    let expired = Intent {
        validity: ("2020-01-01T00:00:00Z", "2020-01-02T00:00:00Z"),
        ..Intent::default()
    };
    profile.refused(&expired, "binding not applicable")?;
    let unknown_deployment = Intent {
        deployment: "elsewhere",
        ..Intent::default()
    };
    profile.refused(
        &unknown_deployment,
        "provider deployment does not match its grant",
    )?;
    let foreign_service = Intent {
        service: "https://api.openai.com/v2",
        ..Intent::default()
    };
    profile.refused(
        &foreign_service,
        "provider deployment does not match its grant",
    )?;
    let unsupported_auth = Intent {
        auth: r#"{ scheme = "query", name = "key" }"#,
        ..Intent::default()
    };
    profile.refused(&unsupported_auth, "unsupported provider authentication")?;
    let absent_credential = Intent {
        credential: "ABSENT_API_KEY",
        ..Intent::default()
    };
    profile.refused(&absent_credential, "provider credential unavailable")?;
    assert!(matches!(upstream.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
    let provisioned = Command::new(env!("CARGO_BIN_EXE_northd"))
        .env_clear()
        .arg("--provision-sqlite")
        .arg(directory.join("north.sqlite"))
        .status()?;
    assert!(provisioned.success());
    let (mut daemon, first) = profile.start("127.0.0.1:0".parse()?, &Intent::default())?;
    let address: SocketAddr = first
        .trim()
        .strip_prefix("northd: ready http://")
        .ok_or(first.as_str())?
        .parse()?;
    assert!(address.ip().is_loopback());
    let _session = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
    assert!(daemon.0.try_wait()?.is_none());
    assert!(matches!(upstream.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
    Ok(())
}

fn private_directory() -> Result<(tempfile::TempDir, PathBuf), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(std::env::var_os("HOME").ok_or("private home required")?)?;
    let directory = temp.path().canonicalize()?;
    Ok((temp, directory))
}

fn locked_dataset() -> Result<(String, String), Box<dyn Error>> {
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
fn select(document: &str, directory: &Path, binding: &str) -> Result<PathBuf, Box<dyn Error>> {
    let settings = directory.join(format!("{binding}.toml"));
    fs::write(
        &settings,
        document.replace("binding = \"chat\"", &format!("binding = \"{binding}\"")),
    )?;
    Ok(settings)
}

#[test]
fn one_composition_serves_many_providers_models_wires_and_deployments() -> Result<(), Box<dyn Error>>
{
    let (_temp, directory) = private_directory()?;
    let (registry, digest) = locked_dataset()?;
    let settings = directory.join("many.toml");
    fs::write(
        &settings,
        format!(
            r#"
[daemon]
listen = "127.0.0.1:0"
principal = "test-owner"
scope = "test"
[daemon.text]
binding = "chat"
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
activation_limit = 8
[provider.deployments.openai-bearer]
service = "https://api.openai.com/v1"
proxy = "http://127.0.0.1:1/v1"
authority = "lane-a"
authentication = {{ scheme = "bearer" }}
credential_env = "OPENAI_API_KEY"
[provider.deployments.openai-header]
service = "https://api.openai.com/v1"
proxy = "http://127.0.0.1:2/v1"
authority = "lane-b"
authentication = {{ scheme = "header", name = "x-api-key" }}
credential_env = "SECOND_API_KEY"
[provider.deployments.subq]
service = "https://api.subq.ai/v1"
proxy = "http://127.0.0.1:3/v1"
authority = "lane-c"
authentication = {{ scheme = "bearer" }}
credential_env = "SUBQ_API_KEY"
[provider.bindings.chat]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "openai-bearer"
[provider.bindings.chat-via-header]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "openai-header"
[provider.bindings.chat-on-subq]
offering = "subq/savant-1.4"
surface = "subq/chat-completions"
deployment = "subq"
[provider.bindings.responses]
offering = "openai/gpt-6.3-astra"
surface = "openai/responses"
deployment = "openai-bearer"
[provider.bindings.second-model]
offering = "openai/gpt-6.2-astra"
surface = "openai/chat-completions"
deployment = "openai-bearer"
[provider.bindings.declared]
deployment = "openai-bearer"
[provider.bindings.declared.declared]
provider = "local"
wire = "openai.chat"
model = "private-model"
route = "chat/completions"
capabilities = {{ modalities = {{ input = {{ text = {{}} }}, output = ["text"] }} }}
"#
        ),
    )?;
    let document = fs::read_to_string(&settings)?;
    start_each(
        &document,
        &directory,
        &[
            "chat",
            "chat-via-header",
            "chat-on-subq",
            "responses",
            "second-model",
            "declared",
        ],
    )?;
    Ok(())
}

#[test]
fn an_unselected_binding_neither_blocks_nor_authorizes() -> Result<(), Box<dyn Error>> {
    let (_temp, directory) = private_directory()?;
    let (registry, digest) = locked_dataset()?;
    let settings = directory.join("precedence.toml");
    fs::write(
        &settings,
        format!(
            r#"
[daemon]
listen = "127.0.0.1:0"
principal = "test-owner"
scope = "test"
[daemon.text]
binding = "chat"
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
activation_limit = 8
[provider.deployments.openai-bearer]
service = "https://api.openai.com/v1"
proxy = "http://127.0.0.1:1/v1"
authority = "lane-a"
authentication = {{ scheme = "bearer" }}
credential_env = "OPENAI_API_KEY"
[provider.deployments.absent]
service = "https://api.openai.com/v1"
proxy = "http://127.0.0.1:4/v1"
authority = "lane-d"
authentication = {{ scheme = "bearer" }}
credential_env = "ABSENT_API_KEY"
[provider.bindings.chat]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "openai-bearer"
[provider.bindings.broken]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "absent"
[provider.bindings.unlisted]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "elsewhere"
[provider.bindings.mixed]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "openai-bearer"
[provider.bindings.mixed.declared]
provider = "local"
wire = "openai.chat"
model = "private-model"
route = "chat/completions"
capabilities = {{ modalities = {{ input = {{ text = {{}} }}, output = ["text"] }} }}
"#
        ),
    )?;
    let document = fs::read_to_string(&settings)?;
    // The selected binding starts even though other configured bindings cannot.
    let (mut daemon, first) = launch(&select(&document, &directory, "chat")?)?;
    assert!(first.starts_with("northd: ready http://"), "{first}");
    assert!(daemon.0.try_wait()?.is_none());
    refuse_each(
        &document,
        &directory,
        &[
            ("broken", "provider credential unavailable"),
            ("unlisted", "provider deployment does not match its grant"),
            ("mixed", "required claim is disputed"),
        ],
    )
}

/// Each configured alias is a complete composition on its own.
fn start_each(document: &str, directory: &Path, bindings: &[&str]) -> Result<(), Box<dyn Error>> {
    for binding in bindings {
        let (mut daemon, first) = launch(&select(document, directory, binding)?)?;
        assert!(
            first.starts_with("northd: ready http://"),
            "{binding}: {first}"
        );
        assert!(daemon.0.try_wait()?.is_none());
    }
    Ok(())
}

/// An unselected binding is not resolved; selecting it reports its own cause.
fn refuse_each(
    document: &str,
    directory: &Path,
    cases: &[(&str, &str)],
) -> Result<(), Box<dyn Error>> {
    for (binding, reason) in cases {
        let (mut rejected, first) = launch(&select(document, directory, binding)?)?;
        assert!(first.contains(reason), "{binding}: {first}");
        rejected.wait_failed()?;
    }
    Ok(())
}
