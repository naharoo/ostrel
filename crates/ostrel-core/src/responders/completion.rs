//! What a node does with the result a responder reports: check it, record it, and answer the responder.

use ostrel_backend::types::{
    AttemptRecord, AttemptResult, BranchRecord, CallRecord, Completion, Next, RevisionNumber,
    SessionId, UnsupportedFeature,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_config::ByteSize;
use ostrel_proto::identifiers::{AttemptRef, Branch, CallId, OpId, OpIdError};
use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};
use ostrel_registry::latest_revisions::{LatestRevisions, OpValidity};
use ostrel_registry::schema_validation::PayloadSchema;
use prost_reflect::DescriptorPool;

use crate::attempt_end::{allows_retries, next_after};

use super::result::{
    CheckableResult, ReportedResult, ResultSchema, unchecked_result, validated_result,
};

/// What a node answers a responder's `Result`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResultAck {
    pub accepted: bool,
    /// Whether the responder delivers the result again, possibly through another node.
    pub retry: bool,
}

impl ResultAck {
    pub const ACCEPTED: Self = Self {
        accepted: true,
        retry: false,
    };
    /// Nothing the responder does changes the answer.
    pub const FINAL: Self = Self {
        accepted: false,
        retry: false,
    };
    /// The node could not record the result; the responder delivers it again until the attempt is `GONE`.
    pub const DELIVER_AGAIN: Self = Self {
        accepted: false,
        retry: true,
    };
}

/// Why a node did not accept a responder's result.
#[derive(Debug, thiserror::Error)]
pub enum ResultRefused {
    /// The attempt was never claimed, has already ended, or belongs to another Session.
    #[error("the attempt is not one this Session may complete")]
    UnknownAttempt,
    #[error("another result is already final for the call")]
    AlreadyCompleted,
    #[error("the backend could not record the result: {0}")]
    Backend(BackendError),
    /// The node holds no revision that says what a valid result of this call looks like.
    #[error("this node cannot check a result of call {call_id} against its contract")]
    SchemaUnavailable { call_id: CallId },
    #[error("call {call_id} needs {feature}, which the core loop does not support yet")]
    NotYetSupported {
        call_id: CallId,
        feature: UnsupportedFeature,
    },
    #[error(transparent)]
    Unreadable(UnreadableRecord),
}

/// Why a call's record does not describe a call any node can complete.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnreadableRecord {
    #[error("the record of call {call_id} has no policy snapshot")]
    NoPolicySnapshot { call_id: CallId },
    #[error("the record of call {call_id} names op {named:?}, which is not an op id: {error}")]
    OpNotAnOpId {
        call_id: CallId,
        named: String,
        error: OpIdError,
    },
    #[error("the record of call {call_id} names revision 0")]
    RevisionZero { call_id: CallId },
}

impl ResultRefused {
    /// What the responder is told. Only a Backend the node could not reach asks it to deliver the result
    /// again, which is the one place a node asks an SDK to retry.
    pub fn ack(&self) -> ResultAck {
        match self {
            Self::Backend(error) if error.is_retryable() => ResultAck::DELIVER_AGAIN,
            Self::SchemaUnavailable { .. } => ResultAck::DELIVER_AGAIN,
            Self::UnknownAttempt
            | Self::AlreadyCompleted
            | Self::Backend(_)
            | Self::NotYetSupported { .. }
            | Self::Unreadable(_) => ResultAck::FINAL,
        }
    }
}

impl PartialEq for ResultRefused {
    /// A Backend error carries an adapter's own cause, which no two of them share, so no two of them are
    /// equal; every other refusal compares by what it holds.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::UnknownAttempt, Self::UnknownAttempt)
            | (Self::AlreadyCompleted, Self::AlreadyCompleted) => true,
            (
                Self::SchemaUnavailable { call_id: ours },
                Self::SchemaUnavailable { call_id: theirs },
            ) => ours == theirs,
            (
                Self::NotYetSupported {
                    call_id: ours,
                    feature: our_feature,
                },
                Self::NotYetSupported {
                    call_id: theirs,
                    feature: their_feature,
                },
            ) => ours == theirs && our_feature == their_feature,
            (Self::Unreadable(ours), Self::Unreadable(theirs)) => ours == theirs,
            _ => false,
        }
    }
}

/// Records the result `session` reported for its attempt: the attempt must be one this Session claimed and
/// still holds, and the result must be one the call's contract admits. A result the contract refuses is still
/// recorded — as the failure it makes of the attempt.
pub async fn complete_attempt(
    backend: &dyn Backend,
    latest: &LatestRevisions,
    session: &SessionId,
    attempt: &AttemptRef,
    reported: ReportedResult,
) -> Result<(), ResultRefused> {
    let call_id = attempt.call_id;
    let record = backend
        .call(&call_id)
        .await
        .map_err(ResultRefused::Backend)?
        .ok_or(ResultRefused::UnknownAttempt)?;
    if !holds_attempt(&record, session, attempt) {
        return Err(ResultRefused::UnknownAttempt);
    }
    let snapshot = record
        .init
        .policy
        .as_ref()
        .ok_or(ResultRefused::Unreadable(
            UnreadableRecord::NoPolicySnapshot { call_id },
        ))?;
    let result = match reported.checkable() {
        CheckableResult::OnItsOwn(payloadless) => unchecked_result(payloadless),
        CheckableResult::AgainstContract(with_payload) => {
            let contract = contract_of(backend, latest, &record, call_id).await?;
            validated_result(
                with_payload,
                &ResultSchema {
                    response: &contract.response,
                    pool: &contract.pool,
                    declared_errors: &snapshot.errors,
                    max_response_bytes: ByteSize::from_bytes(snapshot.max_response_bytes),
                },
            )
        }
    };
    let stopping = is_stopping(&record, attempt);
    let next = match retryable_outcome(&result, stopping).filter(|_| allows_retries(&record)) {
        Some(outcome) => next_after(
            &record,
            attempt.attempt,
            &outcome,
            backend.now().await.map_err(ResultRefused::Backend)?,
        ),
        None => Next::Final,
    };
    record_result(backend, attempt, result, next).await
}

/// The outcome of an attempt whose result the policy may retry: a declared error the handler marked retryable,
/// or a failure, which includes an acknowledgement of a cancel the attempt was not stopping for. A response, a
/// declared error that is final and an acknowledgement of a cancel that was asked for are never retried.
fn retryable_outcome(result: &AttemptResult, stopping: bool) -> Option<Outcome> {
    match result {
        AttemptResult::AppError {
            err,
            retryable: true,
        } => Some(Outcome {
            code: OutcomeCode::AppError.into(),
            app_error: err.app_error(true).ok(),
            ..Outcome::default()
        }),
        AttemptResult::Failed {
            detail,
            detail_code,
        } => Some(Outcome {
            code: OutcomeCode::ResponderFailed.into(),
            detail: detail.clone(),
            detail_code: detail_code.clone(),
            ..Outcome::default()
        }),
        AttemptResult::Cancelled if !stopping => Some(Outcome {
            code: OutcomeCode::ResponderFailed.into(),
            detail_code: UNREQUESTED_CANCEL.to_owned(),
            ..Outcome::default()
        }),
        AttemptResult::Ok { .. } | AttemptResult::AppError { .. } | AttemptResult::Cancelled => {
            None
        }
    }
}

const UNREQUESTED_CANCEL: &str = "UNREQUESTED_CANCEL";

fn is_stopping(record: &CallRecord, attempt: &AttemptRef) -> bool {
    record
        .branches
        .iter()
        .filter(|branch| branch.branch == attempt.branch)
        .flat_map(|branch| &branch.attempts)
        .any(|claimed| claimed.attempt == attempt.attempt && claimed.stopping.is_some())
}

/// The response schema and descriptor pool of the revision the call snapshotted.
struct CallContract {
    response: PayloadSchema,
    pool: DescriptorPool,
}

async fn contract_of(
    backend: &dyn Backend,
    latest: &LatestRevisions,
    record: &CallRecord,
    call_id: CallId,
) -> Result<CallContract, ResultRefused> {
    let op: OpId = record.init.op_id.parse().map_err(|error| {
        ResultRefused::Unreadable(UnreadableRecord::OpNotAnOpId {
            call_id,
            named: record.init.op_id.clone(),
            error,
        })
    })?;
    let number = RevisionNumber::try_from(record.init.revision)
        .map_err(|_zero| ResultRefused::Unreadable(UnreadableRecord::RevisionZero { call_id }))?;
    let revision = latest
        .revision_for_call(backend, op.package(), number)
        .await
        .map_err(ResultRefused::Backend)?
        .ok_or(ResultRefused::SchemaUnavailable { call_id })?;
    let OpValidity::Valid(valid) = revision
        .op(&op)
        .ok_or(ResultRefused::SchemaUnavailable { call_id })?
        .validity()
    else {
        return Err(ResultRefused::SchemaUnavailable { call_id });
    };
    Ok(CallContract {
        response: valid.response_schema().clone(),
        pool: revision.pool().clone(),
    })
}

/// Whether the record has the attempt being completed and this Session claimed it. An attempt that already
/// ended is still the Session's: the Backend decides whether a result for it replays the one it accepted.
fn holds_attempt(record: &CallRecord, session: &SessionId, attempt: &AttemptRef) -> bool {
    if attempt.branch != Branch::Unicast {
        return false;
    }
    record
        .branches
        .iter()
        .find(|branch| branch.branch == Branch::Unicast)
        .and_then(|branch: &BranchRecord| {
            branch
                .attempts
                .iter()
                .find(|claimed| claimed.attempt == attempt.attempt)
        })
        .is_some_and(|claimed: &AttemptRecord| claimed.session_id == *session)
}

async fn record_result(
    backend: &dyn Backend,
    attempt: &AttemptRef,
    result: AttemptResult,
    next: Next,
) -> Result<(), ResultRefused> {
    match backend
        .complete(attempt, result, next)
        .await
        .map_err(ResultRefused::Backend)?
    {
        Completion::Accepted { .. } => Ok(()),
        Completion::AlreadyCompleted => Err(ResultRefused::AlreadyCompleted),
        Completion::Gone => Err(ResultRefused::UnknownAttempt),
    }
}

#[cfg(test)]
#[path = "completion_test.rs"]
mod completion_test;
