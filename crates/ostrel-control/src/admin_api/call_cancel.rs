//! `POST /calls/{id}:cancel`: an operator's cancel of one call.
//!
//! The route is `/calls/{id}` with the verb POST, and the `:cancel` the path must end in is read here, so that a
//! POST to a call's own path that is not a cancel is a 404 and not a cancel of something else.

use std::sync::Arc;

use axum::Json;
use axum::extract::Request;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use ostrel_core::audit::{AuditAction, AuditLog};
use ostrel_gateway_proto::identifiers::CallId;
use serde::Serialize;

use super::audit::Actor;
use super::calls::OutcomeBody;
use super::writes::CancelAnswer;
use super::{AdminApiState, Caller, audit, command_body, path, response};

const NO_SUCH_CALL: &str = "no call has this id";
const CANCEL_SUFFIX: &str = ":cancel";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CancelBody {
    call_id: String,
    state: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    cancel_requested: bool,
    made: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<OutcomeBody>,
}

impl From<CancelAnswer> for CancelBody {
    fn from(answer: CancelAnswer) -> Self {
        let CancelAnswer {
            call_id,
            outcome,
            made,
            trace_id: _,
            span_id: _,
        } = answer;
        let finished = outcome.is_some();
        Self {
            call_id: call_id.to_string(),
            state: if finished { "COMPLETED" } else { "RUNNING" },
            cancel_requested: !finished,
            made,
            outcome: outcome.map(OutcomeBody::from),
        }
    }
}

fn refused(
    state: &AdminApiState,
    caller: &Caller,
    target: &str,
    response: Response,
    detail: &str,
) -> Response {
    unmade(&state.audit, &caller.actor, target, response, detail)
}

fn unmade(
    log: &AuditLog,
    actor: &Actor,
    target: &str,
    response: Response,
    detail: &str,
) -> Response {
    audit::record_call_cancel_refused(log, actor, target, detail);
    response
}

pub(super) async fn cancel_call(
    state: &AdminApiState,
    caller: &Caller,
    request: Request,
) -> Response {
    let content_type = request.headers().get(CONTENT_TYPE).cloned();
    let (named, body) = path::params_and_body::<String>(request).await;
    let named = named.unwrap_or_default();
    let id_text = named.strip_suffix(CANCEL_SUFFIX);
    let Some((text, id)) = id_text.and_then(|text| Some((text, text.parse::<CallId>().ok()?)))
    else {
        let target = id_text.unwrap_or(&named);
        return refused(
            state,
            caller,
            target,
            response::missing(NO_SUCH_CALL).into_response(),
            NO_SUCH_CALL,
        );
    };
    let reason = match command_body::object(body, content_type.as_ref(), &["reason"])
        .await
        .and_then(|object| Ok(command_body::reason(&object)?))
    {
        Ok(reason) => reason,
        Err(error) => {
            return refused(state, caller, text, error.answer(), error.detail());
        }
    };
    let command = (id, caller.actor.operator_by(), reason.clone());
    let audit = Arc::clone(&state.audit);
    let actor = caller.actor.clone();
    let write = state.writes.cancel.clone();
    let target = text.to_owned();
    state
        .writes
        .tasks
        .run(async move {
            match write.make(command).await {
                Ok(Some(answer)) => {
                    audit::record_call_cancelled(
                        &audit,
                        &actor,
                        &target,
                        reason.as_str(),
                        answer.made,
                        &answer.trace_id,
                        &answer.span_id,
                    );
                    Json(CancelBody::from(answer)).into_response()
                }
                Ok(None) => unmade(
                    &audit,
                    &actor,
                    &target,
                    response::missing(NO_SUCH_CALL).into_response(),
                    NO_SUCH_CALL,
                ),
                Err(error) => {
                    audit::record_failed_write(
                        &audit,
                        AuditAction::CallCancelled,
                        &actor,
                        &target,
                        &error,
                    );
                    response::write_problem(&error).into_response()
                }
            }
        })
        .await
}
