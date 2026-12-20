//! `GET /calls/{id}/payload?part=request|result[&branch=<group>]`: one payload of a call, shown as JSON to an
//! admin. A `branch` names the group whose branch of a finished Broadcast has its result shown.
//!
//! The route is open to every role so that a refusal for want of the admin role is recorded as a refused view of
//! a payload and not as a bare denial. The role is handed to the read as a clearance, and the read judges it
//! before it reads a payload. Every outcome, shown or refused, is audited with the part.

use axum::extract::Request;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use ostrel_auth::control::ControlRole;
use ostrel_core::inspection::{Clearance, Inspected, InspectionRefused, PayloadPart};
use ostrel_gateway_proto::identifiers::{CallId, GroupName};

use super::query::{Query, QueryError};
use super::response::{self, ProblemResponse};
use super::{AdminApiState, Caller, audit, path};

const NO_SUCH_CALL: &str = "no call has this id";
const BACKEND_UNREAD: &str = "the Backend could not be read";

const fn part_name(part: PayloadPart) -> &'static str {
    match part {
        PayloadPart::Request => "request",
        PayloadPart::Result => "result",
    }
}

/// What a query asks to see: a part of the call, and the branch of its result when it names one.
struct Asked {
    part: PayloadPart,
    branch: Option<String>,
}

fn parse_asked(uri: &Uri) -> Result<Asked, QueryError> {
    let query = Query::parse(uri, &["part", "branch"])?;
    let part = match query.required("part")? {
        "request" => PayloadPart::Request,
        "result" => PayloadPart::Result,
        _other => return Err(QueryError::InvalidPart),
    };
    let branch = query
        .filter("branch")?
        .map(|group| {
            group
                .parse::<GroupName>()
                .map(|_named| group.to_owned())
                .map_err(|_invalid| QueryError::InvalidBranch(group.to_owned()))
        })
        .transpose()?;
    if branch.is_some() && part == PayloadPart::Request {
        return Err(QueryError::BranchOfTheRequest);
    }
    query.refuse_paging()?;
    Ok(Asked { part, branch })
}

/// The problem a refusal of the read is answered with, and the text the audit record keeps of it.
fn refusal_problem(refusal: &InspectionRefused) -> (ProblemResponse, String) {
    let detail = if matches!(refusal, InspectionRefused::Backend(_)) {
        BACKEND_UNREAD.to_owned()
    } else {
        refusal.to_string()
    };
    let (kind, title, status) = match refusal {
        InspectionRefused::NotAdmin | InspectionRefused::NotInspectable { .. } => {
            (response::FORBIDDEN, "Forbidden", StatusCode::FORBIDDEN)
        }
        InspectionRefused::NoSuchCall | InspectionRefused::NoSuchBranch { .. } => {
            (response::NOT_FOUND, "Not found", StatusCode::NOT_FOUND)
        }
        InspectionRefused::RequestGone
        | InspectionRefused::ResultPending
        | InspectionRefused::ResultExpired
        | InspectionRefused::NoResult
        | InspectionRefused::Broadcast
        | InspectionRefused::NotABroadcast
        | InspectionRefused::StreamItems
        | InspectionRefused::Unreadable(_) => {
            (response::CONFLICT, "Conflict", StatusCode::CONFLICT)
        }
        InspectionRefused::KeyUnavailable { .. } | InspectionRefused::Backend(_) => (
            response::UNAVAILABLE,
            "Unavailable",
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    };
    (
        ProblemResponse::new(kind, title, status, detail.clone()),
        detail,
    )
}

/// The answer for a payload that is shown. The payload is already canonical JSON, so it is spliced into the
/// answer and not parsed and written again.
fn shown(call_id: &str, branch: Option<&str>, inspected: &Inspected) -> Response {
    let error_type = inspected
        .error_type
        .as_deref()
        .map_or_default(|error_type| format!(",\"type\":{}", serde_json::Value::from(error_type)));
    let branch =
        branch.map_or_default(|group| format!(",\"branch\":{}", serde_json::Value::from(group)));
    let body = format!(
        "{{\"callId\":{},\"part\":{}{branch}{error_type},\"payload\":{}}}",
        serde_json::Value::from(call_id),
        serde_json::Value::from(part_name(inspected.part)),
        String::from_utf8_lossy(&inspected.json),
    );
    let mut answer = body.into_response();
    answer
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    answer
}

pub(super) async fn payload(state: &AdminApiState, caller: &Caller, request: Request) -> Response {
    let uri = request.uri().clone();
    let named = path::params::<String>(request).await.unwrap_or_default();
    let asked = parse_asked(&uri);
    let part_text = asked.as_ref().ok().map(|asked| part_name(asked.part));
    let branch_text = asked.as_ref().ok().and_then(|asked| asked.branch.clone());
    let refused = |answer: ProblemResponse, detail: &str| {
        audit::record_payload_view_refused(
            &state.audit,
            &caller.actor,
            &named,
            (part_text, branch_text.as_deref()),
            detail,
        );
        answer.into_response()
    };
    let Ok(id) = named.parse::<CallId>() else {
        return refused(response::missing(NO_SUCH_CALL), NO_SUCH_CALL);
    };
    let Asked { part, branch } = match asked {
        Ok(asked) => asked,
        Err(error) => return refused(response::query_problem(&error), &error.to_string()),
    };
    let clearance = if caller.principal.role.holds(ControlRole::Admin) {
        Clearance::Admin
    } else {
        Clearance::NotAdmin
    };
    match state
        .reads
        .payload
        .read((id, part, branch.clone(), clearance))
        .await
    {
        Ok(Ok(inspected)) => {
            audit::record_payload_viewed(
                &state.audit,
                &caller.actor,
                &named,
                (part_name(inspected.part), branch.as_deref()),
            );
            shown(&named, branch.as_deref(), &inspected)
        }
        Ok(Err(refusal)) => {
            let (problem, detail) = refusal_problem(&refusal);
            refused(problem, &detail)
        }
        Err(error) => refused(response::read_problem(&error), &error.to_string()),
    }
}
