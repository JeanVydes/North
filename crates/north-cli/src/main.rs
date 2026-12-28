//! North's headless client and foreground service launcher.
mod args;
mod exchange;

use raep_net::NetworkError;
use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
    process::{Command, ExitCode},
    time::Duration,
};
use thiserror::Error;
use tokio::time::{Instant, timeout_at};

#[cfg(test)]
pub(crate) use args::valid_env;
pub(crate) use args::{Action, parse};
use args::{CommandKind, RemoteAction};
pub(crate) const MAX_PROMPT_BYTES: usize = 64 * 1024;

const USAGE: &str = "Usage: north discover --endpoint <http[s]://host:port> --token-env <NAME>
       north prompt --endpoint <http[s]://host:port> --token-env <NAME> [--binding <alias>] <text>
       north submit --endpoint <http[s]://host:port> --token-env <NAME> [--binding <alias>] <text>
       north invoke --endpoint <http[s]://host:port> --token-env <NAME> [--resource <kind>] [--follow] <name> <version> <json>
       north events --endpoint <http[s]://host:port> --token-env <NAME> [--after <stream>:<sequence>] [--count <n>] [--execution <id>]
       north cancel --endpoint <http[s]://host:port> --token-env <NAME> --execution <id>
       north repl [--endpoint <url>] [--token-env <NAME>] [--config <path>] [--session <id>] [--conversation <id>] [--agent <id>] [--model <provider/model|alias>] [--effort <spec>] [--theme <name>] [--reduced-motion]
       north service run --config <path>";

#[derive(Error, Debug)]
pub(crate) enum Error {
    #[error("{USAGE}")]
    Arguments,
    #[error("expected a nonempty UTF-8 prompt of at most {MAX_PROMPT_BYTES} bytes")]
    Prompt,
    #[error("missing or invalid bearer environment variable")]
    Credential,
    #[error("failed to configure or open the RAEP endpoint")]
    Endpoint(#[from] NetworkError),
    #[error("deadline expired; any submitted execution may still be running")]
    Deadline,
    #[error("local I/O or daemon startup failed")]
    Local(#[from] io::Error),
    #[error(transparent)]
    Repl(#[from] north_cli::repl::app::ReplError),
    #[error(transparent)]
    Communication(#[from] exchange::Error<NetworkError>),
}

fn serve(config: PathBuf) -> Result<ExitCode, Error> {
    let executable =
        env::current_exe()?.with_file_name(format!("northd{}", env::consts::EXE_SUFFIX));
    let mut daemon = Command::new(executable);
    daemon.arg("--config").arg(config);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Replace this foreground process so signals reach the actual service.
        Err(daemon.exec().into())
    }
    #[cfg(not(unix))]
    {
        Ok(if daemon.status()?.success() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }
}

fn run(action: Action) -> Result<ExitCode, Error> {
    match action {
        Action::Help => writeln!(io::stdout().lock(), "{USAGE}")?,
        Action::Serve(config) => return serve(config),
        Action::Repl(args) => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let res = runtime.block_on(north_cli::repl::run_repl(*args));
            runtime.shutdown_timeout(Duration::from_secs(1));
            res?;
        }
        Action::Remote(remote) => {
            let RemoteAction {
                endpoint,
                command,
                options,
                offers,
                timeout,
            } = *remote;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let result = runtime.block_on(async {
                let deadline = Instant::now().checked_add(timeout).ok_or(Error::Deadline)?;
                let exchange = timeout_at(deadline, async {
                    let carrier = endpoint.websocket().await?;
                    exchange::execute_with(
                        carrier,
                        command,
                        options,
                        offers,
                        &mut tokio::io::stdout(),
                    )
                    .await
                    .map_err(Error::from)
                })
                .await
                .map_err(|_| Error::Deadline)??;
                let (result, cleanup) = exchange.finish(deadline).await;
                result.map_err(Error::from)?;
                Ok::<_, Error>(cleanup)
            });
            runtime.shutdown_timeout(Duration::from_secs(1));
            warn_cleanup(&result?);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn warn_cleanup(cleanup: &exchange::Cleanup) {
    for (phase, cause) in [
        ("ACK", cleanup.ack),
        ("Close", cleanup.close),
        ("shutdown", cleanup.shutdown),
    ] {
        if let Some(cause) = cause {
            let _ = writeln!(
                io::stderr().lock(),
                "north: warning: result delivered but RAEP {phase} failed ({cause}); do not resubmit"
            );
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    if args
        .first()
        .is_some_and(|first| first.to_str() == Some("extensions"))
    {
        return match exchange::forward_extensions(&args).map_err(Error::from) {
            Ok(status) => status,
            Err(error) => {
                let _ = writeln!(io::stderr().lock(), "north: {error}");
                ExitCode::FAILURE
            }
        };
    }
    match parse(args.into_iter()).and_then(run) {
        Ok(status) => status,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "north: {error}");
            match error {
                Error::Arguments | Error::Prompt | Error::Credential => ExitCode::from(2),
                Error::Deadline => ExitCode::from(124),
                Error::Endpoint(_) | Error::Communication(_) | Error::Local(_) | Error::Repl(_) => {
                    ExitCode::FAILURE
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/private/cli_args.rs"]
mod tests;
