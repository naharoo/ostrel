//! What a call resource answers: where a call stands, waited on if the caller prefers, and the cancel of a call
//! by its id or by the key it was admitted under. A call that exists is `200` whatever its outcome: the
//! outcome is data of the body, which the node tells in the revision the call ran under.

use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::Response;
use ostrel_core::admission::PayloadForm;
use ostrel_core::admission::caller::Caller;
use ostrel_core::attachments::{CallRefused, UNKNOWN_CALL};
use ostrel_core::call_revision::CallTelling;
use ostrel_core::call_status::{self, CallStatusRefused};
use ostrel_core::cancellation::{CancelReason, CancelResult};
use ostrel_proto::detail_code::ACCEPT_UNSUPPORTED;
use ostrel_proto::identifiers::{CallId, OpId};
use ostrel_proto::ostrel::gateway::v1::{
    CallState, CallStatus, Executed, Outcome, OutcomeCode, RejectReason,
};
use prost::Message as _;
use serde_json::{Map, Value};

use crate::call_document::{call_document, document_needs_telling};
use crate::edge::{ResourceRequest, refusal};
use crate::http_calls::{HttpCalls, TellingOf};
use crate::negotiation::{ResponseForm, response_form};
use crate::prefer::{Prefer, applied_wait};
use crate::route::Route;
use crate::status::{ProblemExtras, problem, set_outcome_headers};

const PROTOBUF: &str = "application/x-protobuf";

/// What of a call a read that waits is waiting to see change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Standing {
    state: CallState,
    cancel_requested: bool,
}

impl Standing {
    fn of(status: &CallStatus) -> Self {
        Self {
            state: status.state(),
            cancel_requested: status.cancel_requested,
        }
    }
}

impl HttpCalls {
    pub(crate) async fn resource_of(&self, request: ResourceRequest) -> Response {
        let ResourceRequest {
            route,
            caller,
            headers,
            body,
        } = request;
        let form = match response_form(&headers, PayloadForm::Json) {
            Ok(ResponseForm::EventStream) | Err(_) => return not_acceptable(),
            Ok(form) => form,
        };
        match route {
            Route::Call { call_id } => self.read_call(caller, &call_id, &headers, form).await,
            Route::CancelCall { call_id } => self.cancel_call(caller, &call_id, &body, form).await,
            Route::CancelByKey { op } => self.cancel_by_key(caller, &op, &body, form).await,
            Route::Invoke { .. } | Route::CallEvents { .. } => {
                refusal(RejectReason::NotFound, "", "no such route")
            }
        }
    }

    async fn read_call(
        &self,
        caller: Caller,
        call_id: &str,
        headers: &HeaderMap,
        form: ResponseForm,
    ) -> Response {
        let Ok(call_id) = call_id.parse::<CallId>() else {
            return unknown_call();
        };
        let wait = Prefer::of(headers).wait;
        let status = self
            .status_waiting(&caller, call_id, wait.filter(|wait| !wait.is_zero()))
            .await;
        let mut response = self.status_response(call_id, status, form).await;
        if let (Some(wait), Ok(applied)) = (
            wait,
            HeaderValue::from_str(&applied_wait(wait.unwrap_or_default())),
        ) {
            let _ = wait;
            response.headers_mut().insert("preference-applied", applied);
        }
        response
    }

    /// Where the call stands, after waiting up to `wait` for its state to change. The watch is opened before the
    /// first read, so a change between the read and the wait is not missed, and the call is read again at every
    /// poll for a node whose Backend announces nothing. A wait that runs out answers with the call as it was
    /// last read.
    async fn status_waiting(
        &self,
        caller: &Caller,
        call_id: CallId,
        wait: Option<Duration>,
    ) -> Result<CallStatus, CallStatusRefused> {
        let mut watch = match wait {
            Some(_) => Some((self.calls.watch)(call_id).await),
            None => None,
        };
        let mut last = self.status_now(caller, call_id).await?;
        let (Some(wait), Some(watch)) = (wait, watch.as_mut()) else {
            return Ok(last);
        };
        if last.state() == CallState::Completed {
            return Ok(last);
        }
        let started = Standing::of(&last);
        let mut hold = self.waits.hold.for_instance(call_id).sleep(wait);
        let poll = self.waits.poll.for_instance(call_id);
        loop {
            tokio::select! {
                biased;
                () = &mut hold => return Ok(last),
                () = poll.sleep(self.settings.poll_interval) => {}
                () = watch.changed() => {}
            }
            last = self.status_now(caller, call_id).await?;
            if Standing::of(&last) != started {
                return Ok(last);
            }
        }
    }

    async fn status_now(
        &self,
        caller: &Caller,
        call_id: CallId,
    ) -> Result<CallStatus, CallStatusRefused> {
        let lookup = (self.calls.look_up)(caller.clone(), call_id, self.listener.clone()).await;
        call_status::call_status(call_id, lookup, true)
    }

    async fn cancel_call(
        &self,
        caller: Caller,
        call_id: &str,
        body: &Bytes,
        form: ResponseForm,
    ) -> Response {
        let Ok(call_id) = call_id.parse::<CallId>() else {
            return unknown_call();
        };
        let fields = match fields_of(body, &["reason"]) {
            Ok(fields) => fields,
            Err(refused) => return refused,
        };
        let reason = match reason_of(&fields) {
            Ok(reason) => reason,
            Err(refused) => return refused,
        };
        let status =
            match (self.calls.cancel_on)(caller.clone(), call_id, reason, self.listener.clone())
                .await
            {
                Ok(CancelResult::Stopping { .. } | CancelResult::Finished { .. }) => {
                    self.status_after_cancel(caller, call_id).await
                }
                Ok(CancelResult::NotFound) => {
                    call_status::call_status(call_id, Err(CallRefused::NotFound { call_id }), true)
                }
                Err(refused) => call_status::call_status(call_id, Err(refused), true),
            };
        self.status_response(call_id, status, form).await
    }

    async fn cancel_by_key(
        &self,
        caller: Caller,
        op: &str,
        body: &Bytes,
        form: ResponseForm,
    ) -> Response {
        let Ok(op) = op.parse::<OpId>() else {
            return unknown_call();
        };
        let fields = match fields_of(body, &["idempotencyKey", "reason"]) {
            Ok(fields) => fields,
            Err(refused) => return refused,
        };
        let Some(Value::String(key)) = fields.get("idempotencyKey") else {
            return invalid("the body needs an idempotencyKey, which is text");
        };
        let reason = match reason_of(&fields) {
            Ok(reason) => reason,
            Err(refused) => return refused,
        };
        match (self.calls.cancel_by_key)(
            caller.clone(),
            op,
            key.clone(),
            reason,
            self.listener.clone(),
        )
        .await
        {
            Ok(CancelResult::Stopping { call_id, .. } | CancelResult::Finished { call_id, .. }) => {
                let status = self.status_after_cancel(caller, call_id).await;
                self.status_response(call_id, status, form).await
            }
            Ok(CancelResult::NotFound) => unknown_call(),
            Err(refused) => problem(&refused.outcome(), &ProblemExtras::default()),
        }
    }

    async fn status_after_cancel(
        &self,
        caller: Caller,
        call_id: CallId,
    ) -> Result<CallStatus, CallStatusRefused> {
        let answer =
            (self.calls.look_up_after_cancel)(caller, call_id, self.listener.clone()).await;
        call_status::cancel_status(call_id, answer)
    }

    /// The answer to a question about a call: `200` with where it stands, or the problem it was refused with.
    async fn status_response(
        &self,
        call_id: CallId,
        status: Result<CallStatus, CallStatusRefused>,
        form: ResponseForm,
    ) -> Response {
        let status = match status {
            Ok(status) => status,
            Err(CallStatusRefused::Rejected(outcome)) => {
                return problem(&outcome, &ProblemExtras::default());
            }
            Err(CallStatusRefused::Internal) => return internal(call_id, None),
        };
        let must_tell = form == ResponseForm::Json && document_needs_telling(&status);
        let telling = if status.op.is_empty() {
            None
        } else {
            match (self.telling)(TellingOf::Call(call_id)).await {
                Ok(telling) => Some(telling),
                Err(unread) => {
                    tracing::warn!(%call_id, reason = %unread, "the revision a call ran under cannot be read");
                    if must_tell {
                        return internal(call_id, status.outcome.as_ref());
                    }
                    None
                }
            }
        };
        let (content_type, body) = match form {
            ResponseForm::Json => match call_document(&status, telling.as_ref()) {
                Ok(document) => ("application/json", document.to_string().into_bytes()),
                Err(refused) => {
                    tracing::warn!(%call_id, reason = %refused, "a call cannot be told");
                    return internal(call_id, status.outcome.as_ref());
                }
            },
            ResponseForm::Protobuf | ResponseForm::EventStream => {
                (PROTOBUF, status.encode_to_vec())
            }
        };
        let mut response = Response::new(Body::from(body));
        let headers = response.headers_mut();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
        match &status.outcome {
            Some(outcome) => set_outcome_headers(
                headers,
                &Outcome {
                    call_id: call_id.to_string(),
                    ..outcome.clone()
                },
            ),
            None => set_outcome_headers_without_outcome(headers, call_id),
        }
        if telling.as_ref().is_some_and(CallTelling::deprecated) {
            headers.insert("deprecation", HeaderValue::from_static("true"));
        }
        response
    }
}

/// The headers of a call that has no outcome yet: it is named, and nothing is said of how it ended.
fn set_outcome_headers_without_outcome(headers: &mut HeaderMap, call_id: CallId) {
    if let Ok(call_id) = HeaderValue::from_str(&call_id.to_string()) {
        headers.insert("ostrel-call-id", call_id);
    }
}

/// The fields of the JSON object a cancel carries, an empty body being an object with none. A field the cancel
/// does not have is refused, so a misspelt `reason` is never read as no reason.
fn fields_of(body: &Bytes, known: &[&str]) -> Result<Map<String, Value>, Response> {
    if body.is_empty() {
        return Ok(Map::new());
    }
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(body) else {
        return Err(invalid("the body is not a JSON object"));
    };
    if let Some(unknown) = fields.keys().find(|name| !known.contains(&name.as_str())) {
        return Err(invalid(&format!("the body has no field `{unknown}`")));
    }
    Ok(fields)
}

fn reason_of(fields: &Map<String, Value>) -> Result<CancelReason, Response> {
    let reason = match fields.get("reason") {
        None => "",
        Some(Value::String(reason)) => reason,
        Some(_) => return Err(invalid("the reason of a cancel is text")),
    };
    CancelReason::try_from(reason).map_err(|refused| invalid(&refused.to_string()))
}

fn invalid(detail: &str) -> Response {
    refusal(RejectReason::InvalidArgument, "", detail)
}

fn not_acceptable() -> Response {
    refusal(
        RejectReason::Unsupported,
        ACCEPT_UNSUPPORTED,
        "a call is read as application/json or application/x-protobuf",
    )
}

/// One answer for a call that is not there, one the party may not have and an id that names none, so that no
/// answer tells which of them it was.
fn unknown_call() -> Response {
    problem(
        &Outcome {
            code: OutcomeCode::Rejected.into(),
            executed: Executed::No.into(),
            reject_reason: RejectReason::NotFound.into(),
            detail: UNKNOWN_CALL.to_owned(),
            ..Outcome::default()
        },
        &ProblemExtras::default(),
    )
}

/// The answer to a question the node could not answer, which keeps what the call did when it is known.
fn internal(call_id: CallId, ended: Option<&Outcome>) -> Response {
    problem(
        &Outcome {
            code: OutcomeCode::Internal.into(),
            executed: ended.map_or(Executed::Unknown.into(), |outcome| outcome.executed),
            attempts: ended.map_or(0, |outcome| outcome.attempts),
            call_id: call_id.to_string(),
            detail: "internal error".to_owned(),
            ..Outcome::default()
        },
        &ProblemExtras::default(),
    )
}

#[cfg(test)]
#[path = "call_resource_test.rs"]
mod call_resource_test;
