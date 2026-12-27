//! Bounded child-process diagnostics for real daemon startup tests.
#[allow(
    dead_code,
    reason = "protocol helpers are used by protocol_startup and compiled in other startup test crates"
)]
pub(crate) mod protocol;

use std::{
    error::Error,
    io::{BufRead, BufReader, Read},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub(super) struct Running(pub(super) Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Running {
    #[allow(dead_code, reason = "shared startup helper used by some test binaries")]
    pub(super) fn wait_failed(&mut self) -> Result<(), Box<dyn Error>> {
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(5))
            .ok_or("deadline")?;
        while Instant::now() < deadline {
            if let Some(status) = self.0.try_wait()? {
                assert!(!status.success());
                return Ok(());
            }
            thread::sleep(Duration::from_millis(5));
        }
        Err("rejected daemon did not exit".into())
    }
}

pub(super) fn launch(command: &mut Command) -> Result<(Running, String), Box<dyn Error>> {
    let mut daemon = Running(
        command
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
