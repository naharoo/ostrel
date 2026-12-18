//! Running one command of `ostrel ctl`.

use ostrel_backend::Clock;
use serde_json::Value;

use super::api::Api;
use super::args::{CtlArgs, CtlCommand};
use super::error::CtlError;
use super::login::{
    Browser, Revocation, Sleeper, SystemBrowser, TokioSleeper, login, refresh_if_expired, revoke,
};
use super::plan::{Fetch, plan};
use super::render::render;
use super::time::unix_seconds;
use crate::cli::Cli;
use crate::control_client::{ControlClient, Method, server_from};
use crate::credentials::CredentialStore;
use crate::io::Io;
use crate::run::Exit;
use crate::terminal;
use crate::token::TokenChain;

/// What a command answered: the text for the output stream, and a note for the error stream.
struct Answered {
    out: String,
    note: Option<String>,
}

/// Runs the command: what it answers to the output stream, why it could not to the error stream. `clock`
/// is what `--since` is counted back from.
pub(crate) async fn run(cli: &Cli, args: &CtlArgs, io: &mut Io<'_>, clock: &dyn Clock) -> Exit {
    run_with(cli, args, io, clock, &TokioSleeper, &SystemBrowser).await
}

/// [`run`], waiting between the polls of a login with `sleeper` and opening the address of a login in a browser
/// with `browser`.
pub(crate) async fn run_with(
    cli: &Cli,
    args: &CtlArgs,
    io: &mut Io<'_>,
    clock: &dyn Clock,
    sleeper: &dyn Sleeper,
    browser: &dyn Browser,
) -> Exit {
    match answer(cli, args, io, clock, sleeper, browser).await {
        Ok(answered) => {
            if let Some(note) = &answered.note {
                note_to(io, note);
            }
            match io.out.write_all(answered.out.as_bytes()) {
                Ok(()) => Exit::Ok,
                Err(unwritable) => refuse(io, &unwritable),
            }
        }
        Err(refusal) => {
            refuse(io, &refusal);
            refusal.exit()
        }
    }
}

fn note_to(io: &mut Io<'_>, note: &str) {
    if writeln!(io.err, "{note}").is_err() {
        tracing::warn!("a note could not be written to the error stream");
    }
}

fn refuse(io: &mut Io<'_>, refusal: &dyn std::fmt::Display) -> Exit {
    note_to(io, &refusal.to_string());
    Exit::Failed
}

const MORE_REMAIN: &str = "more calls remain: run the command again, or give --all";

async fn answer(
    cli: &Cli,
    args: &CtlArgs,
    io: &mut Io<'_>,
    clock: &dyn Clock,
    sleeper: &dyn Sleeper,
    browser: &dyn Browser,
) -> Result<Answered, CtlError> {
    let server =
        server_from(cli.server.as_deref(), io.secrets.env_var).ok_or(CtlError::NoServer)?;
    match args.command {
        CtlCommand::Logout => return logout(&server, cli.insecure_http, io).await,
        CtlCommand::Login => {
            return Ok(Answered {
                out: login(&server, cli.insecure_http, io, clock, sleeper, browser).await?,
                note: None,
            });
        }
        CtlCommand::Whoami
        | CtlCommand::Nodes { .. }
        | CtlCommand::Config { .. }
        | CtlCommand::Contracts { .. }
        | CtlCommand::Ops { .. }
        | CtlCommand::Registrations { .. }
        | CtlCommand::Calls { .. }
        | CtlCommand::Dedup { .. }
        | CtlCommand::Audit { .. } => {}
    }
    let planned = plan(&args.command, clock.wall_now().unix_micros())?;
    refresh_if_expired(&server, cli.insecure_http, io, clock).await?;
    let now_unix = unix_seconds(clock);
    let found = TokenChain::new(&io.secrets, &server, now_unix)
        .found()?
        .ok_or(CtlError::NoToken)?;
    let client = ControlClient::connect(&server, found.token, cli.insecure_http)?;
    let api = Api::new(&client);
    let mut note = None;
    let mut value = match &planned.fetch {
        Fetch::List { path, query, limit } => api.list(path, &borrowed(query), *limit).await?,
        Fetch::One {
            method,
            path,
            query,
            body,
        } => {
            api.call(*method, path, &borrowed(query), body.as_ref())
                .await?
        }
        Fetch::Bulk { path, body, all } => {
            let (value, more) = bulk(&api, path, body, *all).await?;
            note = more.then(|| MORE_REMAIN.to_owned());
            value
        }
    };
    if args.command == CtlCommand::Whoami
        && let Some(members) = value.as_object_mut()
    {
        members.insert(
            "tokenSource".to_owned(),
            Value::String(found.origin.name().to_owned()),
        );
    }
    Ok(Answered {
        out: render(args.output, &planned.layout, &value),
        note,
    })
}

/// Revokes the refresh token of the login to `server` at its issuer and forgets the login, whatever came of the
/// revocation: a login that could not be revoked is forgotten here and the command fails saying so.
async fn logout(server: &str, allow_plain_http: bool, io: &Io<'_>) -> Result<Answered, CtlError> {
    let store = CredentialStore::in_environment(io.secrets.env_var)?;
    let Some(login) = store.find(server)? else {
        return Ok(Answered {
            out: String::new(),
            note: None,
        });
    };
    let revocation = revoke(server, allow_plain_http, &login).await;
    store.forget(server)?;
    let note = match revocation? {
        Revocation::Revoked | Revocation::NothingToRevoke => None,
        Revocation::NotOffered { issuer } => Some(format!(
            "the issuer `{}` names no revocation endpoint: the login was forgotten on this machine and its refresh token stays valid there until it expires",
            terminal::safe(&issuer)
        )),
    };
    Ok(Answered {
        out: String::new(),
        note,
    })
}

fn borrowed<'a>(query: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    query
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect()
}

/// The answer of a bulk cancel and whether calls remain: the one answer of one request, or the sum of the
/// answers of as many requests as it takes with `all`.
async fn bulk(
    api: &Api<'_>,
    path: &str,
    body: &Value,
    all: bool,
) -> Result<(Value, bool), CtlError> {
    let mut total = 0_u64;
    let mut idle = false;
    loop {
        let answered = api
            .call(Method::Post, path, &[], Some(body))
            .await
            .map_err(|cause| interrupted(total, cause))?;
        let cancelled = answered.get("cancelled").and_then(Value::as_u64);
        let more = answered.get("more").and_then(Value::as_bool);
        let (Some(cancelled), Some(more)) = (cancelled, more) else {
            return Err(interrupted(
                total,
                CtlError::Unexpected {
                    status: 200,
                    body: terminal::json_text(&answered, false),
                },
            ));
        };
        total = total.saturating_add(cancelled);
        if !all {
            return Ok((answered, more));
        }
        if !more {
            return Ok((
                serde_json::json!({"cancelled": total, "more": false}),
                false,
            ));
        }
        if cancelled == 0 && idle {
            return Err(interrupted(total, CtlError::NoProgress));
        }
        idle = cancelled == 0;
    }
}

/// The error a bulk cancel stops with, which says what it had cancelled once it had cancelled any.
fn interrupted(cancelled: u64, cause: CtlError) -> CtlError {
    if cancelled == 0 {
        return cause;
    }
    CtlError::BulkInterrupted {
        cancelled,
        cause: Box::new(cause),
    }
}

#[cfg(test)]
#[path = "run_test.rs"]
mod run_test;
