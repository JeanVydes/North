//! Only the parent accepts provider sockets. Process A must leave none queued.
use super::{
    Boot, Check,
    restart::process::{answer, no_retry, wait},
};
use raep_types::{FrameId, SessionId};
use std::{env, fs, io::ErrorKind, net::TcpListener, path::Path, process::Command, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};

const TEST: &str = "store::journal_fixture::port::pre_admit::sealed_absence_after_exit";

pub(super) fn exercise() -> Check {
    let root = tempfile::tempdir()?;
    let witness = FrameId::generate();
    fs::write(root.path().join("parent"), witness.as_str())?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let mut command = Command::new(env::current_exe()?);
    command
        .args(["--exact", TEST])
        .env("NORTH_PRE_ADMIT_ROOT", root.path())
        .env("NORTH_PRE_ADMIT_PARENT", witness.as_str())
        .env(
            "NORTH_PRE_ADMIT_PORT",
            listener.local_addr()?.port().to_string(),
        )
        .env_remove("NORTH_PRE_ADMIT_SESSION")
        .env("NORTH_PROVIDER_JOURNAL_TEST", "test-only")
        .env("NO_PROXY", "*")
        .env("no_proxy", "*");
    wait(&mut command.spawn()?)?;
    no_retry(&listener);
    let session = SessionId::new(read(&root.path().join("barrier"))?)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let gate = {
        let _entered = runtime.enter();
        UnixListener::bind(root.path().join("gate"))?
    };
    let mut child = command
        .env("NORTH_PRE_ADMIT_SESSION", session.as_str())
        .spawn()?;
    let response = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(12), allow_one(&gate, &listener)).await
    });
    wait(&mut child)?;
    response??;
    no_retry(&listener);
    Ok(())
}

fn read(path: &Path) -> Check<String> {
    let file = path.symlink_metadata()?;
    if !file.is_file() || file.len() > 512 {
        return Err("invalid test witness".into());
    }
    Ok(fs::read_to_string(path)?)
}

pub(super) fn boot(root: &Path) -> Check<Boot> {
    let witness = FrameId::new(env::var("NORTH_PRE_ADMIT_PARENT")?)?;
    if !root.is_absolute()
        || !root.symlink_metadata()?.is_dir()
        || read(&root.join("parent"))? != witness.as_str()
        || env::var("NORTH_PROVIDER_JOURNAL_TEST").as_deref() != Ok("test-only")
    {
        return Err("not an isolated process fixture".into());
    }
    let database = root.join("combined");
    let barrier = root.join("barrier");
    match env::var("NORTH_PRE_ADMIT_SESSION") {
        Ok(id) => {
            let file = database.symlink_metadata()?;
            if !file.is_file() || file.len() == 0 || read(&barrier)? != id {
                return Err("missing combined fixture".into());
            }
            Ok(Boot::Reopen(SessionId::new(id)?))
        }
        Err(env::VarError::NotPresent) => {
            for path in [database, barrier] {
                if !path
                    .symlink_metadata()
                    .is_err_and(|err| err.kind() == ErrorKind::NotFound)
                {
                    return Err("refusing fixture overwrite".into());
                }
            }
            Ok(Boot::Reserve)
        }
        Err(error) => Err(error.into()),
    }
}

// Only a child that checked the old callback and sealed absence can pass this
// barrier. No order is inferred from timers or elapsed scheduling delays.
pub(super) async fn before_fresh(root: &Path) -> Check {
    let mut gate = UnixStream::connect(root.join("gate")).await?;
    gate.write_u8(1).await?;
    assert_eq!(gate.read_u8().await?, 2);
    Ok(())
}

async fn allow_one(gate: &UnixListener, listener: &TcpListener) -> Check {
    let (mut child, _) = gate.accept().await?;
    if child.read_u8().await? != 1
        || !listener
            .accept()
            .is_err_and(|e| e.kind() == ErrorKind::WouldBlock)
    {
        return Err("unexpected provider connection before fresh admission".into());
    }
    child.write_u8(2).await?;
    answer(listener).await
}
