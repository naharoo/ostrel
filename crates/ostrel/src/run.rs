//! The run of one subcommand, and the exit it leaves the process with.

use std::fmt::Display;
use std::io::Write;
use std::process::ExitCode;

use ostrel_config::SdkConfig;
use ostrel_core::sdk_support::SupportWindow;

use crate::backend::{self, BackendOpenError};
use crate::cli::{Cli, Command, ConfigCommand, SecretCommand};
use crate::config_check::{self, BackendReach, ConfigProblems, Secrets};
use crate::io::Io;
use crate::{keygen, secret_hash, version};
use crate::{node, signals};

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

/// Why `ostrel migrate` did not migrate.
#[derive(Debug, thiserror::Error)]
enum MigrateRefused {
    #[error("{0}")]
    Config(#[from] ConfigProblems),
    #[error(transparent)]
    Backend(#[from] BackendOpenError),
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

/// Answers what a subcommand found, or refuses with why it could not.
fn answered<T: Display, E: Display>(io: &mut Io<'_>, found: Result<T, E>) -> Exit {
    match found {
        Ok(answer) => printed(io, &answer),
        Err(refusal) => refuse(io.err, &refusal),
    }
}

/// Writes the data layout this node requires, after checking the config that names the Backend.
async fn migrated(cli: &Cli, io: &mut Io<'_>) -> Result<u32, MigrateRefused> {
    let checked = config_check::checked(&cli.config, Secrets::Resolve, &io.secrets)?;
    let opened = backend::open(&checked.config.backend, &io.secrets).await?;
    let layout = backend::migrate(opened.backend.as_ref())
        .await
        .map_err(BackendOpenError::Unmigratable)?;
    Ok(layout)
}

pub async fn run(cli: &Cli, io: &mut Io<'_>) -> Exit {
    match &cli.command {
        Command::Serve => {
            match Box::pin(node::serve(cli, &io.secrets, signals::terminated())).await {
                Ok(()) => Exit::Ok,
                Err(abort) => refuse(io.err, &abort),
            }
        }
        Command::Migrate => {
            let migrated = migrated(cli, io)
                .await
                .map(|layout| format!("the backend is at data layout {layout}"));
            answered(io, migrated)
        }
        Command::Config {
            command:
                ConfigCommand::Check {
                    no_secrets,
                    with_backend,
                },
        } => {
            let secrets = if *no_secrets {
                Secrets::Skip
            } else {
                Secrets::Resolve
            };
            let reach = if *with_backend {
                BackendReach::Contact
            } else {
                BackendReach::Skip
            };
            let checked = config_check::check(&cli.config, secrets, reach, &io.secrets)
                .await
                .map(|()| format!("the cluster config at {} holds", cli.config.display()));
            answered(io, checked)
        }
        Command::Keygen { kind, algorithm } => {
            answered(io, keygen::keys_document(*kind, *algorithm))
        }
        Command::Secret {
            command: SecretCommand::Hash,
        } => {
            let hashed = secret_hash::hash_from(io.input);
            answered(io, hashed)
        }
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
