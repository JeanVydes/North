//! Configuration helpers for the real protocol startup daemon.

use std::{fs, io, net::SocketAddr, path::Path, process::Command};

const TOKEN: &str = "north-fixture-only-protocol-bearer-00001";

pub(crate) fn configure(path: &Path, listen: SocketAddr, limits: &str) -> io::Result<()> {
    fs::write(
        path,
        format!(
            r#"
[daemon]
listen = "{listen}"
principal = "fixture"
scope = "local"

[supervisor]
parallelism = 1
recovery_bound = 1

[raep]
{limits}
"#
        ),
    )
}

pub(crate) fn daemon(path: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_northd"));
    command
        .env_clear()
        .args(["--config"])
        .arg(path)
        .env("NORTH_DAEMON_TOKEN", TOKEN);
    command
}
