//! The one home of how an outcome is told to an HTTP caller: its status, its problem document and the headers
//! that name it. A rejection is told as the outcome it ends the call with, so no refusal has a mapping of its own.

use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, RETRY_AFTER, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use ostrel_gateway_proto::detail_code::{
    ACCEPT_UNSUPPORTED, CONTENT_TYPE_UNSUPPORTED, METHOD_NOT_ALLOWED,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode, RejectReason};
use serde_json::json;

/// The header that says the op the call ran is deprecated.
pub(crate) const DEPRECATION: HeaderName = HeaderName::from_static("deprecation");
/// The header that says which of the caller's preferences the node applied.
pub(crate) const PREFERENCE_APPLIED: HeaderName = HeaderName::from_static("preference-applied");
/// The content type of a body that is protobuf as it is.
pub(crate) const PROTOBUF: &str = "application/x-protobuf";

/// What a problem document carries besides the outcome, which only the party that read the call can supply.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ProblemExtras {
    /// The payload of a declared error, as JSON of its message type.
    pub(crate) app_error_payload: Option<serde_json::Value>,
    /// The outcome and result of each branch of a Broadcast that ended `INCOMPLETE`.
    pub(crate) branches: Option<serde_json::Value>,
}

/// The outcome of a call whose result the node cannot tell, in place of the result: what the call did is kept as
/// the outcome it ended with said, when it is known.
pub(crate) fn untold_result_outcome(ended: Option<&Outcome>) -> Outcome {
    Outcome {
        code: OutcomeCode::Internal.into(),
        executed: ended.map_or(Executed::Unknown.into(), |outcome| outcome.executed),
        attempts: ended.map_or(0, |outcome| outcome.attempts),
        call_id: ended.map_or_else(String::new, |outcome| outcome.call_id.clone()),
        detail: "the result of the call cannot be told".to_owned(),
        ..Outcome::default()
    }
}

/// The status an outcome is answered with; none for the outcome that never answers a request.
pub(crate) fn status_of(outcome: &Outcome) -> Option<StatusCode> {
    match outcome.code() {
        OutcomeCode::Ok => Some(StatusCode::OK),
        OutcomeCode::AppError => Some(StatusCode::UNPROCESSABLE_ENTITY),
        OutcomeCode::Rejected => Some(rejection_status(outcome)),
        OutcomeCode::Throttled => Some(StatusCode::TOO_MANY_REQUESTS),
        OutcomeCode::Overloaded | OutcomeCode::NoResponders | OutcomeCode::Unavailable => {
            Some(StatusCode::SERVICE_UNAVAILABLE)
        }
        OutcomeCode::ResponderLost | OutcomeCode::ResponderFailed | OutcomeCode::Incomplete => {
            Some(StatusCode::BAD_GATEWAY)
        }
        OutcomeCode::DeadlineExceeded => Some(StatusCode::GATEWAY_TIMEOUT),
        OutcomeCode::Cancelled | OutcomeCode::IdempotencyConflict => Some(StatusCode::CONFLICT),
        OutcomeCode::ResultExpired => Some(StatusCode::GONE),
        OutcomeCode::Internal | OutcomeCode::Unspecified => Some(StatusCode::INTERNAL_SERVER_ERROR),
        OutcomeCode::StreamInterrupted => None,
    }
}

/// The status of a rejection, which its reason decides and, for an unsupported request, its detail code.
fn rejection_status(outcome: &Outcome) -> StatusCode {
    match outcome.reject_reason() {
        RejectReason::Unauthenticated => StatusCode::UNAUTHORIZED,
        RejectReason::PermissionDenied => StatusCode::FORBIDDEN,
        RejectReason::InvalidArgument => StatusCode::BAD_REQUEST,
        RejectReason::NotFound => StatusCode::NOT_FOUND,
        RejectReason::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        RejectReason::Unsupported => match outcome.detail_code.as_str() {
            CONTENT_TYPE_UNSUPPORTED => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ACCEPT_UNSUPPORTED => StatusCode::NOT_ACCEPTABLE,
            METHOD_NOT_ALLOWED => StatusCode::METHOD_NOT_ALLOWED,
            _ => StatusCode::BAD_REQUEST,
        },
        RejectReason::PolicyInvalid => StatusCode::SERVICE_UNAVAILABLE,
        RejectReason::IncompatibleContract | RejectReason::SdkUnsupported => {
            StatusCode::BAD_GATEWAY
        }
        RejectReason::Unspecified => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// The problem response of an outcome that is not `OK`: RFC 9457 `application/problem+json`, with the headers
/// that name the outcome.
pub(crate) fn problem(outcome: &Outcome, extras: &ProblemExtras) -> Response {
    let status = status_of(outcome).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let code = outcome.code().as_str_name();
    let retry_after_ms = outcome.retry_after.as_ref().and_then(milliseconds);
    let mut document = json!({
        "type": format!("urn:ostrel:outcome:{code}"),
        "title": title_of(code),
        "status": status.as_u16(),
        "detail": outcome.detail,
        "callId": non_empty(&outcome.call_id),
        "outcome": outcome_json(outcome),
        "appError": outcome.app_error.as_ref().map(|error| json!({
            "type": error.r#type,
            "message": error.message,
            "retryable": error.retryable,
            "payload": extras.app_error_payload,
        })),
        "retryAfterMs": retry_after_ms,
    });
    if let (Some(branches), Some(members)) = (&extras.branches, document.as_object_mut()) {
        members.insert("branches".to_owned(), branches.clone());
    }
    let mut response = Response::new(Body::from(document.to_string()));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    set_outcome_headers(headers, outcome);
    if status == StatusCode::UNAUTHORIZED {
        headers.insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    let retry_after_seconds = retry_after_ms.map(|millis| millis.div_ceil(1_000).max(1));
    if let Some(seconds) = retry_after_seconds {
        headers.insert(RETRY_AFTER, HeaderValue::from(seconds));
    }
    if let Some(limit) = &outcome.quota_limit {
        set_rate_limit_headers(headers, limit, retry_after_seconds.unwrap_or(0));
    }
    response
}

/// The `RateLimit-Policy` and `RateLimit` fields of the IETF draft (version 12, whose `RateLimit` item carries the
/// available quota as `a` and the window as `w`) for the quota that refused a call: the quota is named, its limit
/// and window are the policy, and none of it is available until the retry the answer names.
fn set_rate_limit_headers(
    headers: &mut HeaderMap,
    limit: &ostrel_gateway_proto::ostrel::gateway::v1::QuotaLimit,
    reset_seconds: u64,
) {
    let name = limit.quota.replace('\\', "\\\\").replace('"', "\\\"");
    let window = limit
        .window
        .as_ref()
        .and_then(|window| {
            u64::try_from(window.seconds)
                .ok()
                .map(|seconds| (seconds + u64::from(window.nanos > 0)).max(1))
        })
        .map_or_else(String::new, |seconds| format!(";w={seconds}"));
    let policy = format!("\"{name}\";q={}{window}", limit.limit);
    let remaining = format!("\"{name}\";a=0;w={reset_seconds}");
    for (header, value) in [(RATE_LIMIT_POLICY, policy), (RATE_LIMIT, remaining)] {
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers.insert(header, value);
        }
    }
}

/// The header that names a call, which is all an answer says of a call that has no outcome.
pub(crate) fn set_call_id_header(headers: &mut HeaderMap, call_id: impl std::fmt::Display) {
    if let Ok(call_id) = HeaderValue::from_str(&call_id.to_string())
        && !call_id.is_empty()
    {
        headers.insert(OSTREL_CALL_ID, call_id);
    }
}

/// The headers that name the outcome of a call, whether it answers with a result or with a problem.
pub(crate) fn set_outcome_headers(headers: &mut HeaderMap, outcome: &Outcome) {
    set_call_id_header(headers, &outcome.call_id);
    headers.insert(
        OSTREL_OUTCOME,
        HeaderValue::from_static(outcome.code().as_str_name()),
    );
    if outcome.attempts > 0 {
        headers.insert(OSTREL_ATTEMPTS, HeaderValue::from(outcome.attempts));
    }
}

fn outcome_json(outcome: &Outcome) -> serde_json::Value {
    let mut members = json!({
        "code": outcome.code().as_str_name(),
        "executed": outcome.executed().as_str_name(),
        "detailCode": outcome.detail_code,
        "attempts": outcome.attempts,
    });
    if outcome.reject_reason() != RejectReason::Unspecified
        && let Some(members) = members.as_object_mut()
    {
        members.insert(
            "rejectReason".to_owned(),
            json!(outcome.reject_reason().as_str_name()),
        );
    }
    members
}

fn non_empty(text: &str) -> Option<&str> {
    Some(text).filter(|text| !text.is_empty())
}

/// The whole milliseconds of a duration that is not negative, rounded up so that a retry is never early.
fn milliseconds(duration: &prost_types::Duration) -> Option<u64> {
    let seconds = u64::try_from(duration.seconds).ok()?;
    let nanos = u64::try_from(duration.nanos).ok()?;
    seconds
        .checked_mul(1_000)?
        .checked_add(nanos.div_ceil(1_000_000))
}

/// `RESPONDER_LOST` as `Responder lost`.
fn title_of(code: &str) -> String {
    let mut words = code.to_ascii_lowercase().replace('_', " ");
    if let Some(first) = words.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    words
}

const OSTREL_CALL_ID: HeaderName = HeaderName::from_static("ostrel-call-id");
const RATE_LIMIT_POLICY: HeaderName = HeaderName::from_static("ratelimit-policy");
const RATE_LIMIT: HeaderName = HeaderName::from_static("ratelimit");
const OSTREL_OUTCOME: HeaderName = HeaderName::from_static("ostrel-outcome");
const OSTREL_ATTEMPTS: HeaderName = HeaderName::from_static("ostrel-attempts");

#[cfg(test)]
#[path = "status_test.rs"]
mod status_test;
