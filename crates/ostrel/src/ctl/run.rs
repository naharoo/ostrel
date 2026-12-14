//! Running one command of `ostrel ctl`.

use super::api::Api;
use super::args::CtlArgs;
use super::error::CtlError;
use super::plan::{Fetch, plan};
use super::render::render;
use crate::cli::Cli;
use crate::control_client::{ControlClient, server_from};
use crate::io::Io;
use crate::run::Exit;
use crate::token::{EnvironmentToken, TokenSource as _};

/// Runs the command: what it answers to the output stream, why it could not to the error stream.
pub async fn run(cli: &Cli, args: &CtlArgs, io: &mut Io<'_>) -> Exit {
    match answer(cli, args, io).await {
        Ok(text) => match io.out.write_all(text.as_bytes()) {
            Ok(()) => Exit::Ok,
            Err(unwritable) => refuse(io, &unwritable),
        },
        Err(refusal) => {
            refuse(io, &refusal);
            refusal.exit()
        }
    }
}

fn refuse(io: &mut Io<'_>, refusal: &dyn std::fmt::Display) -> Exit {
    if writeln!(io.err, "{refusal}").is_err() {
        tracing::warn!("a refusal could not be written to the error stream");
    }
    Exit::Failed
}

async fn answer(cli: &Cli, args: &CtlArgs, io: &Io<'_>) -> Result<String, CtlError> {
    let server =
        server_from(cli.server.as_deref(), io.secrets.env_var).ok_or(CtlError::NoServer)?;
    let token = EnvironmentToken::new(&io.secrets)
        .token()
        .ok_or(CtlError::NoToken)?;
    let client = ControlClient::new(&server, token)?;
    let api = Api::new(&client);
    let planned = plan(&args.command);
    let value = match &planned.fetch {
        Fetch::List { path, query, limit } => {
            let query: Vec<(&str, &str)> = query.iter().map(|(k, v)| (*k, v.as_str())).collect();
            api.list(path, &query, *limit).await?
        }
        Fetch::One {
            method,
            path,
            query,
            body,
        } => {
            let query: Vec<(&str, &str)> = query.iter().map(|(k, v)| (*k, v.as_str())).collect();
            api.call(*method, path, &query, body.as_ref()).await?
        }
    };
    Ok(render(args.output, &planned.layout, &value))
}

#[cfg(test)]
#[path = "run_test.rs"]
mod run_test;
