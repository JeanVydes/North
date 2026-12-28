//! `clap` grammar for the headless North client.

use std::path::PathBuf;

#[derive(clap::Parser)]
#[command(
    name = "north",
    about = "Headless North client over the official RAEP carrier",
    disable_help_subcommand = true
)]
pub(super) struct Cli {
    #[command(flatten)]
    pub(super) common: CommonArgs,
    #[command(subcommand)]
    pub(super) command: RootCommand,
}

#[derive(clap::Args)]
pub(super) struct CommonArgs {
    /// RAEP endpoint origin, for example `http://127.0.0.1:8080`
    #[arg(long, global = true)]
    pub(super) endpoint: Option<String>,
    /// Environment variable holding the bearer credential
    #[arg(long = "token-env", global = true)]
    pub(super) token_env: Option<String>,
    /// Overall command deadline in seconds
    #[arg(long = "timeout-seconds", global = true)]
    pub(super) timeout_seconds: Option<u64>,
    /// Existing RAEP session identifier to reattach
    #[arg(long, global = true)]
    pub(super) session: Option<String>,
    /// RAEP agent identifier for a new session
    #[arg(long, global = true)]
    pub(super) agent: Option<String>,
    /// Create a service session without an agent or inference
    #[arg(long, global = true)]
    pub(super) service: bool,
    /// Attachment access when reattaching: `controller`, `observe` or `replace:<attachment-id>`
    #[arg(long, global = true)]
    pub(super) access: Option<String>,
    /// Extension mechanism name to offer during RAEP negotiation (repeatable)
    #[arg(long = "offer", global = true)]
    pub(super) offers: Vec<String>,
    /// Print the created or reattached RAEP binding to stderr
    #[arg(long = "print-session", global = true)]
    pub(super) print_session: bool,
    /// Keep a newly created RAEP session open after the command
    #[arg(long = "keep-session", global = true)]
    pub(super) keep_session: bool,
}

#[derive(clap::Subcommand)]
pub(super) enum RootCommand {
    /// Print the authenticated RAEP discovery result as one JSON line
    Discover,
    /// Run one prompt through North's stock text inference projection
    Prompt {
        #[arg(long)]
        binding: Option<String>,
        #[arg(value_name = "TEXT")]
        text: String,
    },
    /// Submit one prompt and print its execution receipt without consuming events
    Submit {
        #[arg(long)]
        binding: Option<String>,
        #[arg(value_name = "TEXT")]
        text: String,
    },
    /// Invoke one discovered operation with a typed JSON input
    Invoke {
        /// Resource selector: `session`, `server`, `agent:<id>`, `execution:<id>`, `message:<id>`, `extension:<kind>:<id>`
        #[arg(long, default_value = "session")]
        resource: String,
        /// Follow RAEP events when the operation starts an asynchronous execution
        #[arg(long)]
        follow: bool,
        /// Replay RAEP events after `<stream>:<sequence>` when reattaching
        #[arg(long)]
        after: Option<String>,
        name: String,
        version: String,
        json: String,
    },
    /// Attach (or reattach) and print RAEP events as JSON lines
    Events {
        /// Replay RAEP events after `<stream>:<sequence>` when reattaching
        #[arg(long)]
        after: Option<String>,
        /// Stop after this many events
        #[arg(long)]
        count: Option<usize>,
        /// Stop after the terminal event of this execution
        #[arg(long)]
        execution: Option<String>,
    },
    /// Request execution cancellation through RAEP
    Cancel {
        #[arg(long)]
        execution: String,
    },
    /// Run the foreground daemon
    Service {
        #[command(subcommand)]
        command: ServiceSubcommand,
    },
    /// Open the official interactive North REPL
    Repl {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        conversation: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        effort: Option<String>,
        #[arg(long)]
        theme: Option<String>,
        #[arg(long = "reduced-motion")]
        reduced_motion: bool,
    },
}

#[derive(clap::Subcommand)]
pub(super) enum ServiceSubcommand {
    /// Run the foreground daemon with a typed TOML configuration
    Run {
        #[arg(long)]
        config: PathBuf,
    },
}
