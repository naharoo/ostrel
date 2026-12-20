//! A call as an HTTP caller reads it in JSON: its state, its outcome and its result, which is told in the
//! revision the call ran under.

use ostrel_core::attachments::Finished;
use ostrel_core::call_revision::{CallTelling, TellingRefused};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AppError, BranchResult, CallState, CallStatus, Outcome, OutcomeCode, Progress, RejectReason,
};
use prost_types::Timestamp;
use serde_json::{Map, Value, json};

/// Why a call cannot be told as a document.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DocumentRefused {
    /// Something of the call is to be told in its revision, and no telling of it was read.
    #[error("the call has a result or an error that only its revision tells")]
    NoTelling,
    #[error("{0}")]
    Telling(#[from] TellingRefused),
}

/// Whether the JSON document of an answer holds something only the revision its call ran under can tell: the
/// result of a call that ended `OK` (`completed`), a declared error, or the same of a branch. An answer that
/// holds none is a document whatever the revision, which at most tells whether the op is deprecated. The one
/// rule of every path that answers a call: the status of a call resource and the answer of a call held open.
pub(crate) fn answer_needs_telling(
    outcome: Option<&Outcome>,
    completed: bool,
    branches: &[BranchResult],
) -> bool {
    let told = |outcome: &Outcome| outcome.code() == OutcomeCode::Ok || outcome.app_error.is_some();
    outcome.is_some_and(|outcome| told(outcome) && (outcome.app_error.is_some() || completed))
        || branches
            .iter()
            .any(|branch| branch.outcome.as_ref().is_some_and(told))
}

/// [`answer_needs_telling`] of a call status.
pub(crate) fn document_needs_telling(status: &CallStatus) -> bool {
    answer_needs_telling(
        status.outcome.as_ref(),
        status.state() == CallState::Completed,
        &status.branches,
    )
}

/// The document of a call's status. The payload is never in it: the result of a call that ended `OK` is,
/// told as JSON of the response message of its op.
pub(crate) fn call_document(
    status: &CallStatus,
    telling: Option<&CallTelling>,
) -> Result<Value, DocumentRefused> {
    let mut document = Map::new();
    document.insert("callId".to_owned(), json!(status.call_id));
    if !status.op.is_empty() {
        document.insert("op".to_owned(), json!(status.op));
    }
    document.insert("state".to_owned(), json!(status.state().as_str_name()));
    document.insert("cancelRequested".to_owned(), json!(status.cancel_requested));
    if let Some(deadline) = &status.deadline {
        document.insert("deadline".to_owned(), json!(instant(deadline)));
    }
    if let Some(progress) = &status.progress {
        document.insert("progress".to_owned(), progress_document(progress));
    }
    if let Some(outcome) = &status.outcome {
        document.insert("outcome".to_owned(), outcome_document(outcome, telling)?);
        if outcome.code() == OutcomeCode::Ok && status.state() == CallState::Completed {
            let telling = telling.ok_or(DocumentRefused::NoTelling)?;
            document.insert(
                "result".to_owned(),
                told(&telling.result_json(&status.payload)?)?,
            );
        }
    }
    if !status.branches.is_empty() {
        document.insert(
            "branches".to_owned(),
            branches_document(&status.branches, telling)?,
        );
    }
    Ok(Value::Object(document))
}

/// The document of the final event of a call that finished: its outcome and, for a call that is not a Broadcast
/// and ended `OK`, its result. The branches of a Broadcast were sent as events of their own before it.
pub(crate) fn final_document(
    finished: &Finished,
    telling: Option<&CallTelling>,
) -> Result<Value, DocumentRefused> {
    let mut document = Map::new();
    document.insert(
        "outcome".to_owned(),
        outcome_document(&finished.outcome, telling)?,
    );
    if finished.outcome.code() == OutcomeCode::Ok && finished.branches.is_empty() {
        let telling = telling.ok_or(DocumentRefused::NoTelling)?;
        document.insert(
            "result".to_owned(),
            told(&telling.result_json(&finished.response)?)?,
        );
    }
    Ok(Value::Object(document))
}

/// The document of the final event of a streaming call that finished: its outcome alone, for what the call
/// produced was sent as the items of its stream.
pub(crate) fn stream_final_document(
    finished: &Finished,
    telling: Option<&CallTelling>,
) -> Result<Value, DocumentRefused> {
    Ok(json!({ "outcome": outcome_document(&finished.outcome, telling)? }))
}

/// The document of one item of a stream the Responder sent, told in the revision the call ran under.
pub(crate) fn item_document(
    payload: &[u8],
    telling: Option<&CallTelling>,
) -> Result<Value, DocumentRefused> {
    let telling = telling.ok_or(DocumentRefused::NoTelling)?;
    told(&telling.result_json(payload)?)
}

/// The document of a Broadcast that finished: its outcome and the outcome and result of each branch.
pub(crate) fn broadcast_document(
    outcome: &Outcome,
    branches: &[BranchResult],
    telling: &CallTelling,
) -> Result<Value, DocumentRefused> {
    Ok(json!({
        "outcome": outcome_document(outcome, Some(telling))?,
        "branches": branches_document(branches, Some(telling))?,
    }))
}

/// The outcome and result of each branch of a Broadcast, in the order of the call.
pub(crate) fn branches_document(
    branches: &[BranchResult],
    telling: Option<&CallTelling>,
) -> Result<Value, DocumentRefused> {
    branches
        .iter()
        .map(|branch| branch_document(branch, telling))
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

/// The outcome and result of one branch of a Broadcast.
pub(crate) fn branch_document(
    branch: &BranchResult,
    telling: Option<&CallTelling>,
) -> Result<Value, DocumentRefused> {
    let mut document = Map::new();
    document.insert("group".to_owned(), json!(branch.group));
    if let Some(outcome) = &branch.outcome {
        document.insert("outcome".to_owned(), outcome_document(outcome, telling)?);
        if outcome.code() == OutcomeCode::Ok {
            let telling = telling.ok_or(DocumentRefused::NoTelling)?;
            document.insert(
                "result".to_owned(),
                told(&telling.result_json(&branch.payload)?)?,
            );
        }
    }
    Ok(Value::Object(document))
}

/// The outcome of a call, with the payload of its declared error told as JSON of its message type.
pub(crate) fn outcome_document(
    outcome: &Outcome,
    telling: Option<&CallTelling>,
) -> Result<Value, DocumentRefused> {
    let mut document = outcome_members(outcome);
    if let Some(error) = &outcome.app_error {
        document.insert("appError".to_owned(), app_error_document(error, telling)?);
    }
    Ok(Value::Object(document))
}

/// The outcome of a refusal or of a result the node cannot tell, which declare no error and so need no revision.
pub(crate) fn bare_outcome_document(outcome: &Outcome) -> Value {
    Value::Object(outcome_members(outcome))
}

fn outcome_members(outcome: &Outcome) -> Map<String, Value> {
    let mut document = Map::new();
    document.insert("code".to_owned(), json!(outcome.code().as_str_name()));
    document.insert(
        "executed".to_owned(),
        json!(outcome.executed().as_str_name()),
    );
    if outcome.reject_reason() != RejectReason::Unspecified {
        document.insert(
            "rejectReason".to_owned(),
            json!(outcome.reject_reason().as_str_name()),
        );
    }
    if !outcome.detail.is_empty() {
        document.insert("detail".to_owned(), json!(outcome.detail));
    }
    document.insert("detailCode".to_owned(), json!(outcome.detail_code));
    document.insert("attempts".to_owned(), json!(outcome.attempts));
    if !outcome.call_id.is_empty() {
        document.insert("callId".to_owned(), json!(outcome.call_id));
    }
    document
}

fn app_error_document(
    error: &AppError,
    telling: Option<&CallTelling>,
) -> Result<Value, DocumentRefused> {
    Ok(json!({
        "type": error.r#type,
        "message": error.message,
        "retryable": error.retryable,
        "payload": app_error_payload(error, telling)?,
    }))
}

/// The payload of a declared error, told as JSON of its message type.
pub(crate) fn app_error_payload(
    error: &AppError,
    telling: Option<&CallTelling>,
) -> Result<Value, DocumentRefused> {
    let telling = telling.ok_or(DocumentRefused::NoTelling)?;
    told(&telling.declared_error_json(error)?)
}

pub(crate) fn progress_document(progress: &Progress) -> Value {
    let mut document = Map::new();
    if let Some(percent) = progress.percent {
        document.insert("percent".to_owned(), json!(percent));
    }
    document.insert("message".to_owned(), json!(progress.message));
    if let Some(at) = &progress.at {
        document.insert("at".to_owned(), json!(instant(at)));
    }
    Value::Object(document)
}

pub(crate) fn instant(timestamp: &Timestamp) -> String {
    timestamp.to_string()
}

/// The JSON a telling produced, which is JSON of a message and so always parses.
fn told(json: &[u8]) -> Result<Value, DocumentRefused> {
    serde_json::from_slice(json).map_err(|error| {
        DocumentRefused::Telling(TellingRefused::Undecodable(
            ostrel_core::json_transcoding::TranscodeError::Invalid(error.to_string()),
        ))
    })
}

#[cfg(test)]
#[path = "call_document_test.rs"]
mod call_document_test;
