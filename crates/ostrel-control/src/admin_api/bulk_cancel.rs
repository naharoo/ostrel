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
use ostrel_core::audit::AuditLog;
use ostrel_core::call_listing::CallFilter;
use ostrel_core::cancellation::CancelReason;
use ostrel_gateway_proto::identifiers::OpId;
use serde::Serialize;
use serde_json::{Map, Value};

use super::audit::{Actor, BulkDone};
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
    more: bool,
}

/// What leaves a bulk's record when the task that runs it ends without an answer: a panic of the write, or a
/// runtime that stops. The record says how far the bulk got and that nobody knows whether the last cancel was
/// made.
struct BulkGuard {
    audit: Arc<AuditLog>,
    actor: Actor,
    filter: String,
    reason: String,
    progress: BulkProgress,
    armed: bool,
}

impl BulkGuard {
    fn finish(&mut self) {
        self.armed = false;
    }
}

impl Drop for BulkGuard {
    fn drop(&mut self) {
        if self.armed {
            audit::record_bulk_cancelled(
                &self.audit,
                &self.actor,
                &BulkDone {
                    filter: &self.filter,
                    cancelled: self.progress.cancelled(),
                    more: false,
                    stopped_by: Some(&WriteError::Unconfirmed(
                        "the bulk did not finish".to_owned(),
                    )),
                    reason: &self.reason,
                },
            );
        }
    }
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

/// A filter value as the record keeps it: the characters that separate members are escaped.
fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace(',', "\\,")
        .replace('=', "\\=")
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
            Some(format!("{member}={}", escaped(text)))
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

fn stopped(error: &WriteError, cancelled: u64) -> Response {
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
    let content_type = request.headers().get(CONTENT_TYPE).cloned();
    let read = command_body::object(request.into_body(), content_type.as_ref(), &MEMBERS)
        .await
        .and_then(|object| Ok(command(&object)?));
    let command = match read {
        Ok(command) => command,
        Err(error) => {
            audit::record_bulk_cancel_refused(&state.audit, &caller.actor, error.detail());
            return error.answer();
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
        caller.actor.operator_by(),
        reason.clone(),
        progress.clone(),
    );
    state
        .writes
        .tasks
        .run(async move {
            let mut guard = BulkGuard {
                audit: Arc::clone(&audit),
                actor: actor.clone(),
                filter: named.clone(),
                reason: reason.as_str().to_owned(),
                progress: progress.clone(),
                armed: true,
            };
            let done = write
                .make(command)
                .await
                .unwrap_or_else(|error| BulkCancelled {
                    cancelled: progress.cancelled(),
                    more: false,
                    failure: Some(error),
                });
            guard.finish();
            audit::record_bulk_cancelled(
                &audit,
                &actor,
                &BulkDone {
                    filter: &named,
                    cancelled: done.cancelled,
                    more: done.more,
                    stopped_by: done.failure.as_ref(),
                    reason: reason.as_str(),
                },
            );
            match done.failure {
                None => Json(CancelledBody {
                    cancelled: done.cancelled,
                    more: done.more,
                })
                .into_response(),
                Some(error) => stopped(&error, done.cancelled),
            }
        })
        .await
}
