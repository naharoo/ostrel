//! The command line of the `ostrel` binary: its global flags and its subcommands.

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use ostrel_auth::client::TokenSigningAlgorithm;
use ostrel_config::{HostPort, SigningAlgorithm};
use tracing::level_filters::LevelFilter;

/// Where the config file is mounted in the Kubernetes objects Ostrel ships.
pub const DEFAULT_CONFIG_PATH: &str = "/etc/ostrel/ostrel.yaml";

#[derive(Debug, Parser)]
#[command(name = "ostrel", version, about = "The Ostrel RPC gateway")]
pub struct Cli {
    #[arg(long, global = true, default_value = DEFAULT_CONFIG_PATH)]
    pub config: PathBuf,
    #[arg(long, global = true, value_enum, default_value_t = LogFormat::Json)]
    pub log_format: LogFormat,
    #[arg(long, global = true, value_enum, default_value_t = LogLevel::Info)]
    pub log_level: LogLevel,
    /// The base URL of the cluster's control port; `OSTREL_CONTROL_URL` when the flag is absent.
    #[arg(long, global = true)]
    pub server: Option<String>,
    /// Allow a bearer token or login secret to go over plain `http://` to a host that is not this machine.
    #[arg(long, global = true)]
    pub insecure_http: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LogFormat {
    Json,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn filter(self) -> LevelFilter {
        match self {
            Self::Trace => LevelFilter::TRACE,
            Self::Debug => LevelFilter::DEBUG,
            Self::Info => LevelFilter::INFO,
            Self::Warn => LevelFilter::WARN,
            Self::Error => LevelFilter::ERROR,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run a node: its data Listeners, its control port, its ops port and its housekeeping.
    Serve,
    /// Run a single-process node for development: no authentication, the in-memory Backend, loopback only.
    Dev {
        /// Bind the control port, whose UI has no login, to this address instead of the config's. The only way a
        /// dev node listens beyond loopback: anyone who reaches that address is an admin of the node.
        #[arg(long, value_name = "HOST:PORT")]
        control_bind: Option<HostPort>,
        /// Bind the node's one gRPC Listener to this address instead of the config's. The other way a dev node
        /// listens beyond loopback, for a test kit that reaches the node from outside its container: anyone who
        /// reaches that address calls every op as any client.
        #[arg(long, value_name = "HOST:PORT")]
        data_bind: Option<HostPort>,
    },
    /// Initialise or upgrade the Backend's data layout.
    Migrate,
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    Contract {
        #[command(subcommand)]
        command: ContractCommand,
    },
    /// Operate a cluster through its Admin API.
    Ctl(crate::ctl::args::CtlArgs),
    /// Generate a signing key or a payload encryption master key.
    Keygen {
        #[arg(long, value_enum)]
        kind: KeyKind,
        /// The algorithm of a signing key; a payload key has none.
        #[arg(long = "alg", value_parser = token_signing_algorithm)]
        algorithm: Option<TokenSigningAlgorithm>,
    },
    Secret {
        #[command(subcommand)]
        command: SecretCommand,
    },
    /// Print this binary's version, the Gateway protocol it serves and the SDKs it accepts.
    Version,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Load and fully validate the config file.
    Check {
        /// Do not read the `*_env` and `*_file` secret references.
        #[arg(long)]
        no_secrets: bool,
        /// Also reach the Backend the config names.
        #[arg(long)]
        with_backend: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ContractCommand {
    /// Validate a contract without writing it.
    Check {
        #[command(flatten)]
        contract: ContractArgs,
    },
    /// Write a contract as a new revision.
    Push {
        #[command(flatten)]
        contract: ContractArgs,
        /// Override breaking changes; an admin only, and never for an op in use.
        #[arg(long)]
        force: bool,
    },
}

/// What both contract subcommands take: the contract to read and the cluster to reach.
#[derive(Debug, clap::Args)]
pub struct ContractArgs {
    /// The contract package the files declare.
    #[arg(long)]
    pub package: String,
    /// `.proto` sources, or encoded `FileDescriptorSet` files.
    #[arg(required_unless_present = "descriptor_set", num_args = 1..)]
    pub files: Vec<PathBuf>,
    /// A prebuilt, encoded `FileDescriptorSet`, as `buf build -o` writes it.
    #[arg(long = "descriptor-set")]
    pub descriptor_set: Option<PathBuf>,
    /// Directories the imports of `.proto` sources are resolved against.
    #[arg(short = 'I', value_name = "DIR")]
    pub proto_paths: Vec<PathBuf>,
    /// Check against the config alone, which leaves the breaking-change check out.
    #[arg(long)]
    pub offline: bool,
}

#[derive(Debug, Subcommand)]
pub enum SecretCommand {
    /// Read a client secret from stdin and print its argon2id hash.
    Hash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum KeyKind {
    Signing,
    Payload,
}

/// The algorithm a Gateway access token is signed with, spelled as the config spells it. The other
/// algorithms of the config's set verify externally issued tokens and sign nothing.
fn token_signing_algorithm(name: &str) -> Result<TokenSigningAlgorithm, String> {
    match name {
        _ if name == SigningAlgorithm::EdDsa.name() => Ok(TokenSigningAlgorithm::EdDsa),
        _ if name == SigningAlgorithm::Es256.name() => Ok(TokenSigningAlgorithm::Es256),
        other => Err(format!(
            "a signing key is {} or {}, not `{other}`",
            SigningAlgorithm::EdDsa.name(),
            SigningAlgorithm::Es256.name()
        )),
    }
}

#[cfg(test)]
#[path = "cli_test.rs"]
mod cli_test;
