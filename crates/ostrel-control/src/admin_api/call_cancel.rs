//! `POST /calls/{id}:cancel`: an operator's cancel of one call.
//!
//! The route is `/calls/{id}` with the verb POST, and the `:cancel` the path must end in is read here, so that a
//! POST to a call's own path that is not a cancel is a 404 and not a cancel of something else.

use axum::Json;
use axum::body::Body;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use ostrel_core::operator_cancel::{CancelReason, CancelReasonError};
use ostrel_proto::identifiers::CallId;
use serde::Serialize;
use serde_json::Value;

use super::calls::OutcomeBody;
use super::writes::CancelAnswer;
use super::{AdminApiState, Caller, audit, path, response};

const NO_SUCH_CALL: &str = "no call has this id";
const CANCEL_SUFFIX: &str = ":cancel";
const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CancelBody {
    call_id: String,
    state: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    cancel_requested: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<OutcomeBody>,
}

impl From<CancelAnswer> for CancelBody {
    fn from(answer: CancelAnswer) -> Self {
        let CancelAnswer { call_id, outcome } = answer;
        let finished = outcome.is_some();
        Self {
            call_id: call_id.to_string(),
            state: if finished { "COMPLETED" } else { "RUNNING" },
            cancel_requested: !finished,
            outcome: outcome.map(OutcomeBody::from),
        }
    }
}

/// The reason a request body carries, or what is wrong with the body.
async fn reason_of(body: Body) -> Result<CancelReason, String> {
    let bytes = axum::body::to_bytes(body, MAX_BODY_BYTES)
        .await
        .map_err(|_error| "the request body could not be read".to_owned())?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("the request body is not valid JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "the request body is not valid JSON: it is not an object".to_owned())?;
    if let Some(field) = object.keys().find(|field| field.as_str() != "reason") {
        return Err(format!("the request has an unknown field `{field}`"));
    }
    let reason = match object.get("reason") {
        Some(Value::String(reason)) => reason.clone(),
        Some(_) => return Err("the request's `reason` is not a string".to_owned()),
        None => return Err("the request names no `reason`".to_owned()),
    };
    CancelReason::try_from(reason).map_err(|error| match error {
        CancelReasonError::TooLong { characters } => format!(
            "the request's `reason` has {characters} characters, more than {}",
            CancelReason::MAX_CHARACTERS
        ),
    })
}

fn refused(
    state: &AdminApiState,
    caller: &Caller,
    target: &str,
    response: Response,
    detail: &str,
) -> Response {
    audit::record_call_cancel_refused(&state.audit, &caller.actor, target, detail);
    response
}

pub(super) async fn cancel_call(
    state: &AdminApiState,
    caller: &Caller,
    request: Request,
) -> Response {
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
    let reason = match reason_of(body).await {
        Ok(reason) => reason,
        Err(detail) => {
            return refused(
                state,
                caller,
                text,
                response::bad_request(detail.clone()).into_response(),
                &detail,
            );
        }
    };
    let command = (id, caller.actor.subject.clone(), reason.clone());
    match state.writes.cancel.make(command).await {
        Ok(Some(answer)) => {
            audit::record_call_cancelled(&state.audit, &caller.actor, text, reason.as_str());
            Json(CancelBody::from(answer)).into_response()
        }
        Ok(None) => refused(
            state,
            caller,
            text,
            response::missing(NO_SUCH_CALL).into_response(),
            NO_SUCH_CALL,
        ),
        Err(error) => refused(
            state,
            caller,
            text,
            response::write_problem(&error).into_response(),
            &error.to_string(),
        ),
    }
}
