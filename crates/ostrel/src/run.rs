//! The run of one subcommand, and the exit it leaves the process with.

use std::fmt::Display;
use std::io::Write;
use std::process::ExitCode;

use ostrel_config::SdkConfig;
use ostrel_core::sdk_support::SupportWindow;

use crate::backend::{self, BackendOpenError};
use crate::cli::{Cli, Command, ConfigCommand, ContractArgs, ContractCommand, SecretCommand};
use crate::config_check::{self, BackendReach, ConfigProblems, Secrets};
use crate::contract::{
    self, ContractAcceptance, ContractAnswer, ContractEndpoint, ContractRefused,
};
use crate::control_client::ControlClient;
use crate::io::Io;
use crate::node::DecorateBackend;
use crate::token::EnvironmentToken;
use crate::{keygen, secret_hash, version};
use crate::{node, signals};
use ostrel_registry::pipeline::PushMode;

/// What a subcommand leaves the process with. A usage error never reaches here: clap reports it and the
/// entry point gives the process clap's own code for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Ok,
    Failed,
    /// A write the Backend may have applied: not a refusal, and not to be repeated blindly.
    Unconfirmed,
}

impl Exit {
    pub fn code(self) -> u8 {
        match self {
            Self::Ok => 0,
            Self::Failed => 1,
            Self::Unconfirmed => 3,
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

/// Answers what a contract subcommand made of the contract: its warnings to the error stream, so that the
/// output stream holds the answer alone.
fn contract_answered<E: Display>(io: &mut Io<'_>, found: Result<ContractAnswer, E>) -> Exit {
    match found {
        Ok(answer) => {
            for warning in &answer.warnings {
                if writeln!(io.err, "{warning}").is_err() {
                    tracing::warn!("a warning could not be written to the error stream");
                }
            }
            printed(io, &answer.line)
        }
        Err(refusal) => refuse(io.err, &refusal),
    }
}

/// Writes the data layout this node requires, after checking the config that names the Backend.
async fn migrated(cli: &Cli, io: &mut Io<'_>) -> Result<u32, MigrateRefused> {
    let checked = config_check::checked(&cli.config, Secrets::Resolve, &io.secrets)?;
    let opened = backend::open_for_migration(
        &checked.config.backend,
        &io.secrets,
        backend::ConnectRetry::FIRST_CONNECTION,
    )
    .await?;
    let layout = backend::migrate(opened.backend.as_ref())
        .await
        .map_err(BackendOpenError::Unmigratable)?;
    Ok(layout)
}

/// What a contract subcommand made of the contract it was given.
async fn contracted(
    cli: &Cli,
    io: &Io<'_>,
    endpoint: ContractEndpoint,
    contract: &ContractArgs,
    mode: PushMode,
) -> Result<ContractAnswer, ContractRefused> {
    let cluster = if contract.offline {
        None
    } else {
        Some(contract::control_url(
            cli.server.as_deref(),
            io.secrets.env_var,
        )?)
    };
    let files: Vec<_> = contract
        .files
        .iter()
        .chain(&contract.descriptor_set)
        .cloned()
        .collect();
    let descriptor_set = contract::descriptor_set(&files, &contract.proto_paths)?;
    let Some(url) = cluster else {
        return contract::offline(&cli.config, &contract.package, &descriptor_set, &io.secrets)
            .await
            .map(ContractAcceptance::into_answer);
    };
    let token = EnvironmentToken::new(&io.secrets)
        .value()
        .ok_or(ContractRefused::NoToken)?;
    let client = ControlClient::connect(&url, token, cli.insecure_http)?;
    contract::through_control(&client, endpoint, &contract.package, &descriptor_set, mode)
        .await
        .map(ContractAcceptance::into_answer)
}

/// `ostrel config check`: what the config holds, its warnings to the error stream.
async fn config_checked(cli: &Cli, io: &mut Io<'_>, no_secrets: bool, with_backend: bool) -> Exit {
    let secrets = if no_secrets {
        Secrets::Skip
    } else {
        Secrets::Resolve
    };
    let reach = if with_backend {
        BackendReach::Contact
    } else {
        BackendReach::Skip
    };
    let checked = config_check::check(&cli.config, secrets, reach, &io.secrets)
        .await
        .map(|warnings| ContractAnswer {
            line: format!("the cluster config at {} holds", cli.config.display()),
            warnings: warnings
                .iter()
                .map(|warning| format!("warning: {warning}"))
                .collect(),
        });
    contract_answered(io, checked)
}

/// `ostrel contract check` and `push`.
async fn contract_run(cli: &Cli, io: &mut Io<'_>, command: &ContractCommand) -> Exit {
    let (endpoint, contract, mode) = match command {
        ContractCommand::Check { contract } => {
            (ContractEndpoint::Check, contract, PushMode::Normal)
        }
        ContractCommand::Push { contract, force } => (
            ContractEndpoint::Push,
            contract,
            if *force {
                PushMode::Force
            } else {
                PushMode::Normal
            },
        ),
    };
    let contracted = contracted(cli, io, endpoint, contract, mode).await;
    contract_answered(io, contracted)
}

pub async fn run(cli: &Cli, io: &mut Io<'_>) -> Exit {
    run_decorated(cli, io, Box::new(|opened| opened)).await
}

/// Runs the subcommand like [`run`]; a node that `serve` starts runs on the Backend `decorate` makes of the one
/// it opened.
pub async fn run_decorated(cli: &Cli, io: &mut Io<'_>, decorate: DecorateBackend) -> Exit {
    match &cli.command {
        Command::Serve => {
            match Box::pin(node::serve_decorated(
                cli,
                &io.secrets,
                decorate,
                signals::terminated(),
            ))
            .await
            {
                Ok(()) => Exit::Ok,
                Err(abort) => refuse(io.err, &abort),
            }
        }
        Command::Dev {
            control_bind,
            data_bind,
        } => {
            match Box::pin(node::dev(
                cli,
                control_bind.clone(),
                data_bind.clone(),
                &io.secrets,
                &mut *io.err,
                signals::terminated(),
            ))
            .await
            {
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
        } => config_checked(cli, io, *no_secrets, *with_backend).await,
        Command::Contract { command } => contract_run(cli, io, command).await,
        Command::Ctl(args) => {
            crate::ctl::run::run(cli, args, io, &ostrel_backend::SystemClock).await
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
                version::BuildFeatures::compiled(),
            );
            printed(io, &report)
        }
    }
}

#[cfg(test)]
#[path = "run_test.rs"]
mod run_test;
