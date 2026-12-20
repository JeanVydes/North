//! Real composed-host evidence for the native inference services.

#[path = "compose.rs"]
mod compose;
#[path = "daemon.rs"]
mod daemon;
#[path = "fixtures.rs"]
mod fixtures;
#[path = "rejections.rs"]
mod rejections;
#[path = "support.rs"]
mod support;
#[path = "witness.rs"]
mod witness;

use compose::{sync, write_config};
use daemon::{await_file, spawn};
use north_extension_api::ExtensionId;
use north_extension_host::commands::SyncOutcome;
use north_extension_host::layout::InstanceRoot;
use std::str::FromStr;
use std::time::Duration;
use support::{R, prepare_repository, write};

const GRANTS_PROBE: &[&str] = &[
    "primary",
    "duplicate",
    "secondary",
    "custom",
    "custom-responses",
];
const GRANTS_SECOND: &[&str] = &["secondary"];

fn read(path: &std::path::Path) -> R<String> {
    Ok(std::fs::read_to_string(path)?)
}

fn plugin(root: &InstanceRoot, id: &str) -> R<std::path::PathBuf> {
    Ok(root.extension_dir(&ExtensionId::from_str(id)?))
}

fn artifact(root: &InstanceRoot) -> R<std::path::PathBuf> {
    let lock = north_extension_host::lockfile::load(&root.lockfile())?;
    let published = lock.artifact().ok_or("artifact")?;
    Ok(north_extension_host::artifact::path_for(
        root,
        lock.composition(),
        published.digest(),
    ))
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "one sequential acceptance scenario shares a single composed build"
)]
async fn native_inference_services() -> R {
    let _heavy = heavy_guard().await;
    let (tmp, dir) = private_tempdir()?;
    let (witness_addr, witness) = witness::start()?;
    let fixture = prepare_repository(&dir)?;
    let config = dir.join("north.toml");
    let extensions = [
        ("probe", "example-inference-probe"),
        ("second", "example-inference-second"),
        ("multi-a", "example-multi-a"),
        ("multi-b", "example-multi-b"),
        ("multi-reader", "example-multi-reader"),
    ];
    let grants = [
        ("example.inference-probe", GRANTS_PROBE),
        ("example.inference-second", GRANTS_SECOND),
    ];
    write_config(
        &config,
        &dir.join("extensions-repo"),
        &fixture.rev,
        witness_addr,
        &extensions,
        &grants,
    )?;
    let root = compose::root(&config)?;

    // C1-02..C1-23 in one real composed run.
    let synced = sync(&config, &fixture.north);
    if synced.is_err() {
        return Err(format!("sync failed: {synced:?}").into());
    }
    assert!(matches!(synced?, SyncOutcome::Built { .. }));
    let composed = artifact(&root)?;
    let probe_dir = plugin(&root, "example.inference-probe")?;
    let second_dir = plugin(&root, "example.inference-second")?;
    let reader_dir = plugin(&root, "example.multi-reader")?;
    let mut daemon = spawn(&composed, &config)?;
    daemon.wait_ready()?;
    if let Err(error) = await_pair(&probe_dir, &second_dir, &tmp) {
        let _ = daemon.terminate();
        let lines = daemon.drain();
        eprintln!("daemon stderr: {}", lines.join(" | "));
        return Err(error);
    }
    let status = daemon.terminate()?;
    assert!(status.success(), "daemon exit: {status}");

    let probe = read(&probe_dir.join("result.txt"))?;
    assert!(
        probe.contains("list=custom,custom-responses,duplicate,primary,secondary"),
        "{probe}"
    );
    assert!(probe.contains("resolve_alias=Ok(\"primary\")"), "{probe}");
    assert!(probe.contains("resolve_model=Ok(\"secondary\")"), "{probe}");
    assert!(
        probe.contains("unknown_alias=Err(\"BindingUnavailable\")"),
        "{probe}"
    );
    assert!(
        probe.contains("unknown_model=Err(\"ModelUnavailable\")"),
        "{probe}"
    );
    assert!(
        probe.contains("ambiguous=Err(\"AmbiguousModel\")"),
        "{probe}"
    );
    assert!(probe.contains("default=Some(\"primary\")"), "{probe}");
    assert!(
        probe.contains("infer=Ok(\"reply gpt-6.3-astra:Some(3):Some(2)\")"),
        "{probe}"
    );
    assert!(
        probe.contains("unauthorized=Err(\"Unauthorized\")"),
        "{probe}"
    );
    assert!(probe.contains("mismatch=Err(\"ModelMismatch\")"), "{probe}");
    assert!(
        probe.contains("continuity=Err(\"IncompatibleContinuity\")"),
        "{probe}"
    );
    assert!(
        probe.contains("concurrent=Ok(\"reply gpt-6.3-astra:Some(3):Some(2)\")"),
        "{probe}"
    );
    assert!(
        probe.contains("oversized=Err(\"InvalidRequest\")"),
        "{probe}"
    );
    assert!(probe.contains("tokens=Err(\"InvalidRequest\")"), "{probe}");
    assert!(
        probe.contains("responses=Ok(\"reply family/model-b:Some(3):Some(2)\")"),
        "{probe}"
    );
    assert_eq!(
        read(&probe_dir.join("not_ready.txt"))?.trim(),
        "Err(\"NotReady\")"
    );
    let reader = read(&reader_dir.join("result.txt"))?;
    assert!(reader.contains("CardinalityMisuse"), "{reader}");
    assert!(
        reader.contains("all=Ok(\"example.multi-a:multi-a,example.multi-b:multi-b\")"),
        "{reader}"
    );

    let second = read(&second_dir.join("result.txt"))?;
    assert!(second.contains("list=secondary\n"), "{second}");
    assert!(second.contains("primary=Err(\"Unauthorized\")"), "{second}");
    assert!(
        second.contains("secondary=Ok(\"reply gpt-6.2-astra\")"),
        "{second}"
    );
    assert!(
        second.contains("concurrent=\"reply gpt-6.2-astra\""),
        "{second}"
    );

    // The witness proves both wires ran, effective params crossed, and the
    // rejected calls never contacted the provider.
    let observed = witness.observed();
    assert!(
        observed.iter().any(|entry| entry.model == "gpt-6.3-astra"),
        "{observed:?}"
    );
    assert!(
        observed.iter().any(|entry| entry.model == "gpt-6.2-astra"),
        "{observed:?}"
    );
    assert_eq!(
        witness.count_containing("BARRIER"),
        2,
        "both consumers ran concurrently"
    );
    assert_eq!(witness.count_containing("unauthorized"), 0);
    assert_eq!(witness.count_containing("mismatch"), 0);
    assert_eq!(witness.count_containing("continuity"), 0);
    let primary = observed
        .iter()
        .find(|entry| entry.body.contains("hello inference"))
        .ok_or("primary request missing")?;
    assert!(
        primary.body.contains("\"max_tokens\":64"),
        "effective params crossed: {}",
        primary.body
    );

    // C1-24: renaming the installation alias keeps authorization identity.
    std::fs::remove_file(probe_dir.join("result.txt"))?;
    let renamed = [("probe-renamed", "example-inference-probe")];
    let mut aliased = renamed.to_vec();
    aliased.extend_from_slice(&extensions[1..]);
    write_config(
        &config,
        &dir.join("extensions-repo"),
        &fixture.rev,
        witness_addr,
        &aliased,
        &grants,
    )?;
    assert!(matches!(
        sync(&config, &fixture.north)?,
        SyncOutcome::Reused { .. }
    ));
    let mut daemon = spawn(&composed, &config)?;
    daemon.wait_ready()?;
    await_file(&probe_dir.join("result.txt"), Duration::from_secs(180))?;
    assert!(daemon.terminate()?.success());
    assert!(read(&probe_dir.join("result.txt"))?.contains("infer=Ok("));

    // B06: with generation capacity one, recovery after cancelling the public
    // call discriminates a real release from a merely timed-out client. The
    // witness never completes the held request on its own.
    write(&probe_dir.join("mode.txt"), "cancel\n")?;
    write(&second_dir.join("mode.txt"), "idle\n")?;
    let runtime_config =
        std::fs::read_to_string(&config)?.replace("parallelism = 4", "parallelism = 1");
    write(&config, &runtime_config)?;
    assert!(matches!(
        sync(&config, &fixture.north)?,
        SyncOutcome::Reused { .. }
    ));
    std::fs::remove_file(probe_dir.join("result.txt"))?;
    let mut daemon = spawn(&composed, &config)?;
    daemon.wait_ready()?;
    await_file(&probe_dir.join("result.txt"), Duration::from_secs(180))?;
    assert!(daemon.terminate()?.success());
    let cancellation = read(&probe_dir.join("result.txt"))?;
    assert!(cancellation.contains("cancel=timed-out"), "{cancellation}");
    assert!(cancellation.contains("recovered=Ok("), "{cancellation}");
    assert_eq!(
        witness.count_containing("HOLD request"),
        1,
        "no re-execution of the cancelled request"
    );
    assert_eq!(witness.count_containing("after cancel"), 1);
    Ok(())
}

fn await_pair(probe: &std::path::Path, second: &std::path::Path, tmp: &tempfile::TempDir) -> R {
    let deadline = std::time::Instant::now()
        .checked_add(Duration::from_secs(180))
        .ok_or("deadline")?;
    loop {
        let probe_ready = probe.join("result.txt").is_file();
        let second_ready = second.join("result.txt").is_file();
        if probe_ready && second_ready {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            for dir in [probe, second] {
                for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    let path = entry.path();
                    if path.is_file() {
                        eprintln!(
                            "{}: {}",
                            path.display(),
                            std::fs::read_to_string(&path).unwrap_or_default()
                        );
                    }
                }
            }
            let _ = tmp;
            return Err("consumers did not finish".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

async fn heavy_guard() -> tokio::sync::MutexGuard<'static, ()> {
    static HEAVY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    HEAVY.lock().await
}

fn private_tempdir() -> R<(tempfile::TempDir, std::path::PathBuf)> {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let dir = temp.path().canonicalize()?;
    Ok((temp, dir))
}
