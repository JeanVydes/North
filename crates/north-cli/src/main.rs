//! North's headless client and foreground service launcher.
mod exchange;

use north_selection::BindingAlias;
use raep_net::{Endpoint, NetworkError};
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

const USAGE: &str = "Usage: north discover --endpoint <http[s]://host:port> --token-env <NAME>\n       north prompt --endpoint <http[s]://host:port> --token-env <NAME> [--binding <alias>] <text>\n       north invoke --endpoint <http[s]://host:port> --token-env <NAME> <name> <version> <json>\n       north service run --config <path>";
const MAX_PROMPT_BYTES: usize = 64 * 1024;
const DEADLINE: Duration = Duration::from_secs(120);

#[derive(Error, Debug)]
enum Error {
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
    Communication(#[from] exchange::Error<NetworkError>),
}

enum CommandKind {
    Discover,
    Prompt {
        text: String,
        binding: Option<BindingAlias>,
    },
    Invoke(Box<raep_types::OperationContractId>, String),
}

enum Action {
    Help,
    Serve(PathBuf),
    Remote {
        endpoint: Endpoint,
        command: CommandKind,
    },
}

fn parse(args: impl Iterator<Item = OsString>) -> Result<Action, Error> {
    let args: Vec<_> = args.take(9).collect();
    match args.as_slice() {
        [help] if help == "--help" || help == "-h" => Ok(Action::Help),
        [service, run, flag, config]
            if service == "service" && run == "run" && flag == "--config" && !config.is_empty() =>
        {
            Ok(Action::Serve(config.into()))
        }
        [verb, endpoint, origin, token, name, rest @ ..]
            if endpoint == "--endpoint" && token == "--token-env" =>
        {
            let command = match rest {
                [] if verb == "discover" => CommandKind::Discover,
                [input] if verb == "prompt" => CommandKind::Prompt {
                    text: prompt_text(input)?,
                    binding: None,
                },
                [flag, alias, input] if verb == "prompt" && flag == "--binding" => {
                    let alias = alias
                        .to_str()
                        .ok_or(Error::Prompt)?
                        .parse::<BindingAlias>()
                        .map_err(|_| Error::Prompt)?;
                    CommandKind::Prompt {
                        text: prompt_text(input)?,
                        binding: Some(alias),
                    }
                }
                [name, version, input] if verb == "invoke" => {
                    let contract = raep_types::OperationContractId {
                        name: name
                            .to_str()
                            .ok_or(Error::Arguments)?
                            .parse()
                            .map_err(|_| Error::Arguments)?,
                        version: version
                            .to_str()
                            .ok_or(Error::Arguments)?
                            .parse()
                            .map_err(|_| Error::Arguments)?,
                    };
                    let body = input
                        .to_str()
                        .filter(|s| !s.is_empty() && s.len() <= MAX_PROMPT_BYTES)
                        .ok_or(Error::Arguments)?;
                    CommandKind::Invoke(Box::new(contract), body.to_owned())
                }
                _ => return Err(Error::Arguments),
            };
            let origin = origin.to_str().ok_or(Error::Arguments)?;
            let name = name
                .to_str()
                .filter(|s| valid_env(s))
                .ok_or(Error::Credential)?;
            let bearer = env::var(name).map_err(|_| Error::Credential)?;
            if !(32..=256).contains(&bearer.len()) || !bearer.bytes().all(|b| b.is_ascii_graphic())
            {
                return Err(Error::Credential);
            }
            Ok(Action::Remote {
                endpoint: Endpoint::new(origin, &bearer)?,
                command,
            })
        }
        _ => Err(Error::Arguments),
    }
}

fn prompt_text(input: &OsString) -> Result<String, Error> {
    input
        .to_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= MAX_PROMPT_BYTES)
        .ok_or(Error::Prompt)
        .map(ToOwned::to_owned)
}

fn valid_env(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b'_' | b'a'..=b'z' | b'A'..=b'Z'))
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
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
        Action::Remote { endpoint, command } => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let result = runtime.block_on(async {
                let deadline = Instant::now()
                    .checked_add(DEADLINE)
                    .ok_or(Error::Deadline)?;
                let exchange = timeout_at(deadline, async {
                    let carrier = endpoint.websocket().await?;
                    exchange::execute(carrier, command, &mut tokio::io::stdout())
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
                Error::Endpoint(_) | Error::Communication(_) | Error::Local(_) => ExitCode::FAILURE,
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/private/cli_args.rs"]
mod tests;
