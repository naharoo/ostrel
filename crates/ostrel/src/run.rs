//! The run of one subcommand, and the exit it leaves the process with.

use std::fmt::Display;
use std::io::Write;
use std::process::ExitCode;

use ostrel_config::SdkConfig;
use ostrel_core::sdk_support::SupportWindow;

use crate::cli::{Cli, Command, SecretCommand};
use crate::io::Io;
use crate::{keygen, secret_hash, version};

/// What a subcommand leaves the process with. A usage error never reaches here: clap reports it and the
/// entry point gives the process clap's own code for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Ok,
    Failed,
}

impl Exit {
    pub fn code(self) -> u8 {
        match self {
            Self::Ok => 0,
            Self::Failed => 1,
        }
    }
}

impl From<Exit> for ExitCode {
    fn from(exit: Exit) -> Self {
        Self::from(exit.code())
    }
}

/// Writes `refusal` to the error stream and leaves the command failed. Nothing of it reaches the output
/// stream, so what a subcommand prints there stays machine-readable.
fn refuse(err: &mut dyn Write, refusal: &dyn Display) -> Exit {
    if writeln!(err, "{refusal}").is_err() {
        tracing::warn!("a refusal could not be written to the error stream");
    }
    Exit::Failed
}

/// Prints one line of what a subcommand answers, or fails because the output stream would not take it.
fn printed(io: &mut Io<'_>, line: &dyn Display) -> Exit {
    match writeln!(io.out, "{line}") {
        Ok(()) => Exit::Ok,
        Err(unwritable) => refuse(io.err, &unwritable),
    }
}

#[expect(
    clippy::unused_async,
    reason = "the one entry of every subcommand, and the subcommands that read the Backend are async"
)]
pub async fn run(cli: &Cli, io: &mut Io<'_>) -> Exit {
    match &cli.command {
        Command::Keygen { kind, algorithm } => match keygen::keys_document(*kind, *algorithm) {
            Ok(document) => printed(io, &document),
            Err(refused) => refuse(io.err, &refused),
        },
        Command::Secret {
            command: SecretCommand::Hash,
        } => match secret_hash::hash_from(io.input) {
            Ok(hash) => printed(io, &hash),
            Err(refused) => refuse(io.err, &refused),
        },
        Command::Version => {
            let release = version::binary_release();
            let report = version::report(
                version::BINARY_VERSION,
                release,
                &SupportWindow::new(release, &SdkConfig::default()),
            );
            printed(io, &report)
        }
    }
}

#[cfg(test)]
#[path = "run_test.rs"]
mod run_test;
