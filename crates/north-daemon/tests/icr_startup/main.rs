//! Real daemon admission before any provider request. The model service is a
//! nonblocking sentinel: no startup variant should establish a connection.

#![cfg(all(target_os = "linux", feature = "stock-sqlite"))]

mod cases;
#[path = "../startup/mod.rs"]
mod startup;
mod support;

use icr::{Registry, ledger::RegistrySchemaVersion, publication};
use norte::Digest;
use std::{
    error::Error,
    fs, io,
    net::{SocketAddr, TcpListener, TcpStream},
    process::Command,
    time::Duration,
};
use support::*;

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
