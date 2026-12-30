//! `GET /calls`: the summaries of the calls the Backend holds.
//!
//! What leaves a call is decided here and nowhere else: every field of a summary and of an outcome is named in
//! the destructuring of its serialiser, so a field added to either does not compile until it is either serialised
//! or deliberately left out. A payload never leaves, nor does anything a Responder wrote as free text.

use axum::Json;
use axum::http::Uri;
use axum::response::{IntoResponse, Response};
use ostrel_core::call_listing::{CallFilter, CallState, CallSummary, Cursor, Page, StateFilter};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AppError, Executed, Outcome, OutcomeCode, RejectReason,
};
use serde::Serialize;

use super::AdminApiState;
use super::query::{Query, QueryError};
use super::response;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CallSummaryBody {
    call_id: String,
    op: String,
    state: &'static str,
    tenant: String,
    scope: String,
    client_id: String,
    admitted_at_unix_us: i64,
    deadline_unix_us: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<OutcomeBody>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OutcomeBody {
    code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    executed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reject_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    app_error: Option<AppErrorBody>,
    #[serde(skip_serializing_if = "String::is_empty")]
    detail: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    detail_code: String,
    attempts: u32,
}

/// The type and retryability of an error a Responder reported: its payload and its message are the Responder's
/// own text and data, which no listing shows.
#[derive(Serialize)]
struct AppErrorBody {
    r#type: String,
    retryable: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CallsPage {
    items: Vec<CallSummaryBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
    /// Only on a read that allowed a partial list: the shards whose calls are missing from `items`.
    #[serde(skip_serializing_if = "Option::is_none")]
    incomplete_shards: Option<Vec<u16>>,
}

pub(super) fn state_name(state: CallState) -> &'static str {
    match state {
        CallState::Admitted => "ADMITTED",
        CallState::Waiting => "WAITING",
        CallState::Queued => "QUEUED",
        CallState::Running => "RUNNING",
        CallState::Backoff => "BACKOFF",
        CallState::Completed => "COMPLETED",
    }
}

pub(super) fn state_filter(name: &str) -> Result<StateFilter, QueryError> {
    if name == "NON_TERMINAL" {
        return Ok(StateFilter::NonTerminal);
    }
    [
        CallState::Admitted,
        CallState::Waiting,
        CallState::Queued,
        CallState::Running,
        CallState::Backoff,
        CallState::Completed,
    ]
    .into_iter()
    .find(|state| state_name(*state) == name)
    .map(StateFilter::Is)
    .ok_or(QueryError::InvalidState)
}

pub(super) fn enum_name<E: TryFrom<i32>>(value: i32, name: impl Fn(&E) -> &'static str) -> String {
    E::try_from(value).map_or_else(
        |_unknown| format!("UNKNOWN_{value}"),
        |known| name(&known).to_owned(),
    )
}

impl From<Outcome> for OutcomeBody {
    fn from(outcome: Outcome) -> Self {
        let Outcome {
            code,
            executed,
            reject_reason,
            app_error,
            detail,
            detail_code,
            attempts,
            retry_after: _,
            call_id: _,
            quota_limit: _,
        } = outcome;
        Self {
            code: enum_name::<OutcomeCode>(code, OutcomeCode::as_str_name),
            executed: (executed != Executed::Unspecified as i32)
                .then(|| enum_name::<Executed>(executed, Executed::as_str_name)),
            reject_reason: (reject_reason != RejectReason::Unspecified as i32)
                .then(|| enum_name::<RejectReason>(reject_reason, RejectReason::as_str_name)),
            app_error: app_error.map(|error| {
                let AppError {
                    r#type,
                    payload: _,
                    retryable,
                    message: _,
                } = error;
                AppErrorBody { r#type, retryable }
            }),
            detail,
            detail_code,
            attempts,
        }
    }
}

impl From<CallSummary> for CallSummaryBody {
    fn from(summary: CallSummary) -> Self {
        let CallSummary {
            call_id,
            op,
            state,
            tenant,
            scope,
            client_id,
            admitted_at,
            deadline,
            outcome,
        } = summary;
        Self {
            call_id: call_id.to_string(),
            op: op.to_string(),
            state: state_name(state),
            tenant,
            scope,
            client_id,
            admitted_at_unix_us: admitted_at.unix_micros(),
            deadline_unix_us: deadline.unix_micros(),
            outcome: outcome.map(OutcomeBody::from),
        }
    }
}

fn parse(uri: &Uri) -> Result<(CallFilter, Page, bool), QueryError> {
    let query = Query::parse(
        uri,
        &["op", "state", "tenant", "client_id", "since", "partial"],
    )?;
    let partial = match query.filter("partial")? {
        None => false,
        Some("allow") => true,
        Some(_other) => return Err(QueryError::InvalidPartial),
    };
    let filter = CallFilter {
        op: query
            .filter("op")?
            .map(|text| {
                text.parse::<OpId>()
                    .map_err(|error| QueryError::InvalidOp(error.to_string()))
            })
            .transpose()?,
        client_id: query.filter("client_id")?.map(str::to_owned),
        tenant: query.filter("tenant")?.map(str::to_owned),
        state: query.filter("state")?.map(state_filter).transpose()?,
        since: query.since()?,
    };
    Ok((filter, query.page()?, partial))
}

pub(super) async fn calls(state: &AdminApiState, uri: &Uri) -> Response {
    let (filter, page, partial) = match parse(uri) {
        Ok(query) => query,
        Err(error) => return response::query_problem(&error).into_response(),
    };
    if partial {
        return match state.reads.calls_shown.read((filter, page)).await {
            Ok(shown) => Json(CallsPage {
                incomplete_shards: Some(
                    shown.unanswered().iter().map(|shard| shard.get()).collect(),
                ),
                items: shown
                    .shown()
                    .items
                    .iter()
                    .cloned()
                    .map(CallSummaryBody::from)
                    .collect(),
                next: shown.shown().next.as_ref().map(Cursor::to_string),
            })
            .into_response(),
            Err(error) => response::read_problem(&error).into_response(),
        };
    }
    match state.reads.calls.read((filter, page)).await {
        Ok(page) => Json(CallsPage {
            items: page.items.into_iter().map(CallSummaryBody::from).collect(),
            next: page.next.as_ref().map(Cursor::to_string),
            incomplete_shards: None,
        })
        .into_response(),
        Err(error) => response::read_problem(&error).into_response(),
    }
}
