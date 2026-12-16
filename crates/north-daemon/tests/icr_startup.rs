//! Real daemon admission before any provider request. The model service is a
//! nonblocking sentinel: no startup variant should establish a connection.

#![cfg(target_os = "linux")]

use std::{
    error::Error,
    fs,
    io::{self, BufRead, BufReader, Read},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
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

/// Keep diagnostic IO bounded even if the process never announces readiness.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn launch(config: &Path) -> Result<(Running, String), Box<dyn Error>> {
    let mut daemon = Running(
        Command::new(env!("CARGO_BIN_EXE_northd"))
            .arg("--config")
            .arg(config)
            .env(
                "NORTH_DAEMON_TOKEN",
                "north-fixture-only-control-secret-00001",
            )
            .env("OPENAI_API_KEY", "local-fixture-only")
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let pipe = daemon.0.stderr.take().ok_or("missing child diagnostics")?;
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(pipe.take(4096))
            .read_line(&mut line)
            .map(|_| line);
        let _ = tx.send(result);
    });
    let first = rx.recv_timeout(Duration::from_secs(15));
    if first.is_err() {
        let _ = daemon.0.kill();
    }
    reader.join().map_err(|_| "failed diagnostic reader")?;
    Ok((daemon, first??))
}

struct Profile<'a> {
    directory: &'a Path,
    registry: &'a Path,
    digest: Digest,
    endpoint: SocketAddr,
    as_of: &'static str,
}

impl Profile<'_> {
    fn start(
        &self,
        listener: SocketAddr,
        model: &str,
        mode: &str,
    ) -> Result<(Running, String), Box<dyn Error>> {
        let config = self.directory.join("northd.json");
        let database = serde_json::to_string(&self.directory.join("north.sqlite"))?;
        let registry = serde_json::to_string(self.registry)?;
        let digest = serde_json::to_string(&self.digest)?;
        let model = serde_json::to_string(model)?;
        let mode = serde_json::to_string(mode)?;
        let endpoint = self.endpoint;
        let as_of = serde_json::to_string(self.as_of)?;
        // Deliberately author the user's configuration independently of daemon DTOs.
        fs::write(
            &config,
            format!(
                r#"{{
           "listen":"{listener}", "database":{database}, "principal":"test-owner", "scope":"test",
           "parallelism":1,"recovery_bound":8,
           "provider":{{
              "provider":"openai","model":{model},"base_url":"http://{endpoint}/v1",
              "route":"chat/completions","credential_env":"OPENAI_API_KEY",
              "selection":{{"mode":"icr","registry":{registry},"digest":{digest},
                 "request":{{"offering":"openai/gpt-6.3-astra","surface":"openai/chat-completions",
                   "operation":"generation","conditions":{{"execution":[{{"mode":{mode}}}],
                     "validity":{{"start":"2026-12-14T09:00:00Z","end":"2026-12-14T10:00:00Z"}}}},
                   "as_of":{as_of}}}
              }}
           }}
        }}"#
            ),
        )?;
        launch(&config)
    }

    fn refused(&self, model: &str, mode: &str, reason: &str) -> Result<(), Box<dyn Error>> {
        // A premature bind would fail with address-in-use, not the ICR category.
        let occupied = TcpListener::bind("127.0.0.1:0")?;
        let (mut daemon, first) = self.start(occupied.local_addr()?, model, mode)?;
        assert!(
            first.contains("registry binding rejected") && first.contains(reason),
            "{first}"
        );
        assert!(!self.directory.join("north.sqlite").exists());
        let deadline = std::time::Instant::now()
            .checked_add(Duration::from_secs(5))
            .ok_or("deadline")?;
        while std::time::Instant::now() < deadline {
            if let Some(status) = daemon.0.try_wait()? {
                assert!(!status.success());
                return Ok(());
            }
            thread::yield_now();
        }
        Err("rejected profile did not exit".into())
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
        as_of: "2026-12-14T09:00:00Z",
    };
    profile.refused("gpt-6.3-astra", "stream", "digest or schema")?;
    profile.digest = verified;
    profile.refused("different-model", "stream", "binding identity mismatch")?;
    profile.refused(
        "gpt-6.3-astra",
        "unary",
        "required capability is unsupported",
    )?;
    profile.as_of = "2026-12-14T10:00:00Z";
    profile.refused("gpt-6.3-astra", "stream", "binding not applicable")?;
    profile.as_of = "2026-12-14T09:00:00Z";
    assert!(matches!(upstream.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
    let provisioned = Command::new(env!("CARGO_BIN_EXE_northd"))
        .env_clear()
        .arg("--provision-sqlite")
        .arg(directory.join("north.sqlite"))
        .status()?;
    assert!(provisioned.success());
    let (mut daemon, first) = profile.start("127.0.0.1:0".parse()?, "gpt-6.3-astra", "stream")?;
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
