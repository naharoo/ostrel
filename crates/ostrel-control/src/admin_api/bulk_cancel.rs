//! `POST /calls:cancel`: an operator's cancel of every call a filter matches.
//!
//! A filter that names none of its members would cancel every call by omission, so it is refused: cancelling
//! everything has to be asked for by naming what everything is.

use std::sync::Arc;

use axum::Json;
use axum::extract::Request;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use ostrel_core::call_listing::CallFilter;
use ostrel_core::operator_cancel::CancelReason;
use ostrel_proto::identifiers::OpId;
use serde::Serialize;
use serde_json::{Map, Value};

use super::calls::state_filter;
use super::response::{self, ProblemResponse};
use super::writes::{BulkCancelled, BulkProgress, WriteError};
use super::{AdminApiState, Caller, audit, command_body};

const MEMBERS: [&str; 5] = ["op", "client_id", "tenant", "state", "reason"];
const NAMES_NOTHING: &str =
    "the request's filter names none of `op`, `client_id`, `tenant` and `state`";

#[derive(Serialize)]
struct CancelledBody {
    cancelled: u64,
}

/// A problem that says how far the bulk got before it failed.
#[derive(Serialize)]
struct StoppedBody {
    #[serde(flatten)]
    problem: ProblemResponse,
    cancelled: u64,
    partial: bool,
}

/// The filter a request names, as the text the audit record keeps it in.
struct Command {
    filter: CallFilter,
    named: String,
    reason: CancelReason,
}

fn command(object: &Map<String, Value>) -> Result<Command, String> {
    let reason = command_body::reason(object)?;
    let op = command_body::optional_text(object, "op")?
        .map(|text| {
            text.parse::<OpId>()
                .map_err(|error| format!("the request's `op` is not an op id: {error}"))
        })
        .transpose()?;
    let client_id = command_body::optional_text(object, "client_id")?;
    let tenant = command_body::optional_text(object, "tenant")?;
    let state = command_body::optional_text(object, "state")?
        .map(|name| {
            state_filter(name)
                .map_err(|_error| "the request's `state` is not a call state".to_owned())
        })
        .transpose()?;
    let named = ["op", "client_id", "tenant", "state"]
        .into_iter()
        .filter_map(|member| {
            let text = object.get(member)?.as_str()?;
            Some(format!("{member}={text}"))
        })
        .collect::<Vec<_>>()
        .join(",");
    if named.is_empty() {
        return Err(NAMES_NOTHING.to_owned());
    }
    Ok(Command {
        filter: CallFilter {
            op,
            client_id: client_id.map(str::to_owned),
            tenant: tenant.map(str::to_owned),
            state,
            since: None,
        },
        named,
        reason,
    })
}

fn stopped(error: &super::writes::WriteError, cancelled: u64) -> Response {
    let problem = response::write_problem(error);
    let status = StatusCode::from_u16(problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut answer = (
        status,
        Json(StoppedBody {
            problem,
            cancelled,
            partial: cancelled > 0,
        }),
    )
        .into_response();
    answer.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static(response::PROBLEM_JSON),
    );
    answer
}

pub(super) async fn bulk_cancel(
    state: &AdminApiState,
    caller: &Caller,
    request: Request,
) -> Response {
    let read = command_body::object(request.into_body(), &MEMBERS)
        .await
        .and_then(|object| command(&object));
    let command = match read {
        Ok(command) => command,
        Err(detail) => {
            audit::record_bulk_cancel_refused(&state.audit, &caller.actor, &detail);
            return response::bad_request(detail).into_response();
        }
    };
    let Command {
        filter,
        named,
        reason,
    } = command;
    let audit = Arc::clone(&state.audit);
    let actor = caller.actor.clone();
    let write = state.writes.cancel_matching.clone();
    let progress = BulkProgress::default();
    let command = (
        filter,
        caller.actor.subject.clone(),
        reason.clone(),
        progress,
    );
    state
        .writes
        .tasks
        .run(async move {
            let done = write
                .make(command)
                .await
                .unwrap_or_else(|error| BulkCancelled {
                    cancelled: 0,
                    more: false,
                    failure: Some(error),
                });
            match done.failure {
                None => {
                    audit::record_bulk_cancelled(
                        &audit,
                        &actor,
                        &named,
                        done.cancelled,
                        None,
                        reason.as_str(),
                    );
                    Json(CancelledBody {
                        cancelled: done.cancelled,
                    })
                    .into_response()
                }
                Some(error)
                    if done.cancelled == 0 && !matches!(error, WriteError::Unconfirmed(_)) =>
                {
                    audit::record_bulk_cancel_refused(&audit, &actor, &error.to_string());
                    stopped(&error, 0)
                }
                Some(error) => {
                    audit::record_bulk_cancelled(
                        &audit,
                        &actor,
                        &named,
                        done.cancelled,
                        Some(&error),
                        reason.as_str(),
                    );
                    stopped(&error, done.cancelled)
                }
            }
        })
        .await
}
