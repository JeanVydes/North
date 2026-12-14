//! North's headless client and foreground service launcher.
mod discovery;
mod exchange;
#[cfg(target_os = "linux")]
#[path = "../../local_service/client.rs"]
mod local_instance;
#[cfg(target_os = "linux")]
#[path = "../../local_service.rs"]
mod local_service;
#[cfg(target_os = "linux")]
mod service;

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

const COMMON_USAGE: &str = "Usage: north prompt --endpoint <http[s]://host:port> --token-env <NAME> <text>\n       north discover --endpoint <http[s]://host:port> --token-env <NAME>\n       north service run --config <path>";
#[cfg(target_os = "linux")]
const INSTANCE_USAGE: &str =
    " [--instance <absolute-path>]\n       north service status --instance <absolute-path>";
#[cfg(not(target_os = "linux"))]
const INSTANCE_USAGE: &str = "";
const MAX_PROMPT_BYTES: usize = 64 * 1024;
const DEADLINE: Duration = Duration::from_secs(120);

#[derive(Error, Debug)]
enum Error {
    #[error("{COMMON_USAGE}{INSTANCE_USAGE}")]
    Arguments,
    #[error("expected a nonempty UTF-8 prompt of at most {MAX_PROMPT_BYTES} bytes")]
    Prompt,
    #[error("missing or invalid bearer environment variable")]
    Credential,
    #[error("failed to configure or open the RAEP endpoint")]
    Endpoint(#[from] NetworkError),
    #[error("deadline expired; any submitted execution may still be running")]
    Deadline,
    #[error("discovery deadline expired; no execution was submitted")]
    DiscoveryDeadline,
    #[error("could not write the bounded discovery report")]
    DiscoveryOutput(#[source] io::Error),
    #[error("local I/O or daemon startup failed")]
    Local(#[from] io::Error),
    #[cfg(target_os = "linux")]
    #[error(transparent)]
    Status(#[from] service::Error),
    #[error(transparent)]
    Communication(#[from] exchange::Error<NetworkError>),
}

enum Action {
    Help,
    Serve {
        config: PathBuf,
        instance: Option<PathBuf>,
    },
    #[cfg(target_os = "linux")]
    Status(PathBuf),
    Discover(Endpoint),
    Prompt {
        endpoint: Endpoint,
        text: String,
    },
}

fn parse(args: impl Iterator<Item = OsString>) -> Result<Action, Error> {
    let args: Vec<_> = args.take(7).collect();
    match args.as_slice() {
        [help] if help == "--help" || help == "-h" => Ok(Action::Help),
        [service, run, flag, config, rest @ ..]
            if service == "service" && run == "run" && flag == "--config" && !config.is_empty() =>
        {
            let instance = match rest {
                [] => None,
                #[cfg(target_os = "linux")]
                args => Some(instance_path(args)?),
                #[cfg(not(target_os = "linux"))]
                _ => return Err(Error::Arguments),
            };
            Ok(Action::Serve {
                config: config.into(),
                instance,
            })
        }
        #[cfg(target_os = "linux")]
        [service, status, rest @ ..] if service == "service" && status == "status" => {
            Ok(Action::Status(instance_path(rest)?))
        }
        [cmd, flag, origin, token, name]
            if cmd == "discover" && flag == "--endpoint" && token == "--token-env" =>
        {
            Ok(Action::Discover(endpoint(origin, name)?))
        }
        [prompt, endpoint, origin, token, name, input]
            if prompt == "prompt" && endpoint == "--endpoint" && token == "--token-env" =>
        {
            parse_prompt(origin, name, input)
        }
        _ => Err(Error::Arguments),
    }
}

#[cfg(target_os = "linux")]
fn instance_path(args: &[OsString]) -> Result<PathBuf, Error> {
    match args {
        [flag, path] if flag == "--instance" && std::path::Path::new(path).is_absolute() => {
            Ok(path.into())
        }
        _ => Err(Error::Arguments),
    }
}

fn parse_prompt(
    origin: &std::ffi::OsStr,
    name: &std::ffi::OsStr,
    input: &std::ffi::OsStr,
) -> Result<Action, Error> {
    let text = input
        .to_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= MAX_PROMPT_BYTES)
        .ok_or(Error::Prompt)?;
    Ok(Action::Prompt {
        endpoint: endpoint(origin, name)?,
        text: text.to_owned(),
    })
}

fn endpoint(origin: &std::ffi::OsStr, name: &std::ffi::OsStr) -> Result<Endpoint, Error> {
    let origin = origin.to_str().ok_or(Error::Arguments)?;
    let name = name
        .to_str()
        .filter(|s| valid_env(s))
        .ok_or(Error::Credential)?;
    let bearer = env::var(name).map_err(|_| Error::Credential)?;
    if !(32..=256).contains(&bearer.len()) || !bearer.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::Credential);
    }
    Ok(Endpoint::new(origin, &bearer)?)
}

fn valid_env(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b'_' | b'a'..=b'z' | b'A'..=b'Z'))
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn serve(config: PathBuf, instance: Option<PathBuf>) -> Result<ExitCode, Error> {
    let executable =
        env::current_exe()?.with_file_name(format!("northd{}", env::consts::EXE_SUFFIX));
    let mut daemon = Command::new(executable);
    daemon.arg("--config").arg(config);
    if let Some(path) = instance {
        daemon.arg("--instance").arg(path);
    }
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
        Action::Help => writeln!(io::stdout().lock(), "{COMMON_USAGE}{INSTANCE_USAGE}")?,
        Action::Serve { config, instance } => return serve(config, instance),
        #[cfg(target_os = "linux")]
        Action::Status(path) => {
            drive(service::status(path))??;
            writeln!(io::stdout().lock(), "ready")?;
        }
        Action::Discover(endpoint) => {
            let report =
                drive(async { tokio::time::timeout(DEADLINE, discovery::fetch(endpoint)).await })?
                    .map_err(|_| Error::DiscoveryDeadline)??;
            report
                .write(io::stdout().lock())
                .map_err(Error::DiscoveryOutput)?;
        }
        Action::Prompt { endpoint, text } => {
            drive(async {
                tokio::time::timeout(DEADLINE, async {
                    let carrier = endpoint.websocket().await?;
                    exchange::prompt(carrier, text, &mut tokio::io::stdout()).await?;
                    Ok::<(), Error>(())
                })
                .await
            })?
            .map_err(|_| Error::Deadline)??;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn drive<F: Future>(task: F) -> io::Result<F::Output> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(task);
    runtime.shutdown_timeout(Duration::from_secs(1));
    Ok(result)
}

fn main() -> ExitCode {
    match parse(env::args_os().skip(1)).and_then(run) {
        Ok(status) => status,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "north: {error}");
            match error {
                Error::Arguments | Error::Prompt | Error::Credential => ExitCode::from(2),
                #[cfg(target_os = "linux")]
                Error::Status(service::Error::Deadline) => ExitCode::from(124),
                #[cfg(target_os = "linux")]
                Error::Status(_) => ExitCode::FAILURE,
                Error::Deadline | Error::DiscoveryDeadline => ExitCode::from(124),
                Error::Endpoint(_)
                | Error::Communication(_)
                | Error::DiscoveryOutput(_)
                | Error::Local(_) => ExitCode::FAILURE,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Error, OsString, parse, valid_env};

    #[test]
    fn only_an_explicit_foreground_instance_can_be_launched() {
        let parse_args = |args: &[&str]| parse(args.iter().map(OsString::from));
        let service = ["service", "run", "--config", "profile.toml"];
        assert!(matches!(
            parse_args(&service), Ok(Action::Serve { config, instance: None }) if config == std::path::Path::new("profile.toml")
        ));
        for invalid in [
            &["service", "run"][..],
            &["service", "run", "--config", ""],
            &["service", "run", "--config", "a", "b"],
            &["service", "stop", "--pid", "1"],
            &[
                "prompt",
                "--endpoint",
                "http://127.0.0.1",
                "--token",
                "secret",
                "request",
            ],
        ] {
            assert!(matches!(parse_args(invalid), Err(Error::Arguments)));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_status_has_no_remote_or_owner_fallback() {
        let args = |args: &str| parse(args.split_ascii_whitespace().map(OsString::from));
        assert!(matches!(
            args("service status --instance /private/north.instance"),
            Ok(Action::Status(_))
        ));
        assert!(matches!(
            args("service run --config profile --instance /private/north.instance"),
            Ok(Action::Serve {
                instance: Some(_),
                ..
            })
        ));
        for invalid in [
            "service status --instance relative",
            "service status --instance http://localhost",
            "service status --instance /private/north.instance --token-env OWNER",
            "service status --config /profile",
            "service run --config profile --instance relative",
        ] {
            assert!(matches!(args(invalid), Err(Error::Arguments)));
        }
    }

    #[test]
    fn environment_names_are_not_assignments_or_expansions() {
        assert!(valid_env("NORTH_TOKEN_1"));
        for name in ["", "=abc", "TOKEN=value", "$TOKEN", "2NAME", "with space"] {
            assert!(!valid_env(name));
        }
    }
}
