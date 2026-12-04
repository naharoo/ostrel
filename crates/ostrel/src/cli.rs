//! The command line of the `ostrel` binary: its global flags and its subcommands.

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use ostrel_auth::client::TokenSigningAlgorithm;
use ostrel_config::SigningAlgorithm;
use tracing::level_filters::LevelFilter;

/// Where the config file is mounted in the Kubernetes objects Ostrel ships.
const DEFAULT_CONFIG_PATH: &str = "/etc/ostrel/ostrel.yaml";

#[derive(Debug, Parser)]
#[command(name = "ostrel", version, about = "The Ostrel RPC gateway")]
pub struct Cli {
    #[arg(long, global = true, default_value = DEFAULT_CONFIG_PATH)]
    pub config: PathBuf,
    #[arg(long, global = true, value_enum, default_value_t = LogFormat::Json)]
    pub log_format: LogFormat,
    #[arg(long, global = true, value_enum, default_value_t = LogLevel::Info)]
    pub log_level: LogLevel,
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
    /// Initialise or upgrade the Backend's data layout.
    Migrate,
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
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
