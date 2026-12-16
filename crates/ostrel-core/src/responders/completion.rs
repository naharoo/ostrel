//! What a node does with the result a responder reports: check it, record it, and answer the responder.

use ostrel_backend::types::{
    AttemptRecord, AttemptResult, BranchRecord, CallRecord, Completion, Made, Next, Resolve,
    ResolveReason, ResolveTarget, RevisionNumber, SessionId,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_config::ByteSize;
use ostrel_proto::identifiers::{AttemptRef, CallId, OpId, OpIdError};
use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};
use ostrel_registry::latest_revisions::{LatestRevisions, OpValidity};
use ostrel_registry::schema_validation::PayloadSchema;
use prost_reflect::DescriptorPool;

use crate::attempt_end::{allows_retries, next_after};
use crate::call_log::{CallLogContext, LogTrace};
use crate::dispatch::retry_timers::RetryTimers;
use crate::payload_log::{PayloadLine, log_payload, rendered};
use crate::payload_seal::{PayloadSeal, SealFailure};
use crate::retry_decision::BackoffDraw;
use crate::sealed_result::{ResultHome, seal_result};

use super::Undeliverable;
use super::result::{
    CheckableResult, PayloadResult, ReportedResult, ResultSchema, unchecked_result,
    validated_result,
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
    /// The key provider could not be reached for the key that seals the result, which it may be later.
    #[error("the key that seals the result of call {call_id} cannot be had yet: {failure}")]
    KeyUnavailable {
        call_id: CallId,
        failure: SealFailure,
    },
    /// The node holds no revision that says what a valid result of this call looks like.
    #[error("this node cannot check a result of call {call_id} against its contract")]
    SchemaUnavailable { call_id: CallId },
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
            Self::SchemaUnavailable { .. } | Self::KeyUnavailable { .. } => {
                ResultAck::DELIVER_AGAIN
            }
            Self::UnknownAttempt
            | Self::AlreadyCompleted
            | Self::Backend(_)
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
            (Self::Unreadable(ours), Self::Unreadable(theirs)) => ours == theirs,
            (
                Self::KeyUnavailable {
                    call_id: ours,
                    failure: our_failure,
                },
                Self::KeyUnavailable {
                    call_id: theirs,
                    failure: their_failure,
                },
            ) => ours == theirs && our_failure == their_failure,
            _ => false,
        }
    }
}

/// Records the result `session` reported for its attempt: the attempt must be one this Session claimed and
/// still holds, and the result must be one the call's contract admits. A result the contract refuses is still
/// recorded — as the failure it makes of the attempt.
#[expect(
    clippy::too_many_arguments,
    reason = "a result is recorded against the Backend, the revisions, the Session and attempt, the report, and the draws, timers and seal of the node"
)]
pub async fn complete_attempt(
    backend: &dyn Backend,
    latest: &LatestRevisions,
    session: &SessionId,
    attempt: &AttemptRef,
    reported: ReportedResult,
    draw: &BackoffDraw<'_>,
    retries: &RetryTimers,
    seal: &PayloadSeal,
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
    let mut to_log = None;
    let result = match reported.checkable() {
        CheckableResult::OnItsOwn(payloadless) => unchecked_result(payloadless),
        CheckableResult::AgainstContract(with_payload) => {
            let contract = contract_of(backend, latest, &record, call_id).await?;
            let logged = snapshot.log_payloads.then(|| with_payload.clone());
            let result = validated_result(
                with_payload,
                &ResultSchema {
                    response: &contract.response,
                    pool: &contract.pool,
                    declared_errors: &snapshot.errors,
                    max_response_bytes: ByteSize::from_bytes(snapshot.max_response_bytes),
                },
            );
            to_log = logged.map(|payload| (payload, contract));
            result
        }
    };
    let result = match seal_result(
        seal,
        &ResultHome::of_record(&record),
        &call_id.to_string(),
        result,
    )
    .await
    {
        Ok(sealed) => sealed,
        Err(failure) if failure.is_transient() => {
            return Err(ResultRefused::KeyUnavailable { call_id, failure });
        }
        Err(failure) => {
            tracing::warn!(%failure, %call_id, "the result of a call cannot be sealed: the call ends");
            return end_call_without_key(backend, call_id).await;
        }
    };
    let next = match retryable_outcome(&result).filter(|_| allows_retries(&record)) {
        Some(outcome) => next_after(
            &record,
            &attempt.branch,
            attempt.attempt,
            &outcome,
            backend.now().await.map_err(ResultRefused::Backend)?,
            draw,
        ),
        None => Next::Final,
    };
    let made = record_result(backend, attempt, result, next, retries).await?;
    if let (Some((payload, contract)), Made::New) = (&to_log, made) {
        log_result_payload(&record, attempt, payload, contract);
    }
    Ok(())
}

/// Ends a call whose result cannot be sealed for a key the provider refuses: it is not recorded in the clear,
/// and a Responder that delivered it again would be refused again.
async fn end_call_without_key(backend: &dyn Backend, call_id: CallId) -> Result<(), ResultRefused> {
    let ended = Resolve {
        reason: ResolveReason::Fail {
            outcome: Outcome {
                code: OutcomeCode::Internal.into(),
                detail: Undeliverable::KeyUnavailable.to_string(),
                detail_code: Undeliverable::KeyUnavailable.detail_code().to_owned(),
                ..Outcome::default()
            },
        },
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    };
    backend
        .resolve(ended)
        .await
        .map_err(ResultRefused::Backend)?;
    Ok(())
}

/// The payload a responder reported, written for an op that logs payloads, in the context of its attempt.
fn log_result_payload(
    record: &CallRecord,
    attempt: &AttemptRef,
    reported: &PayloadResult,
    contract: &CallContract,
) {
    let mut context = CallLogContext::of(attempt.call_id)
        .attempt(attempt.attempt)
        .client(&record.init.client_id, &record.init.tenant);
    if let Ok(op) = record.init.op_id.parse::<OpId>() {
        context = context.op(&op);
    }
    if let Some(trace) = LogTrace::of_record(record) {
        context = context.in_call_trace(&trace);
        if let Some(span) = record
            .branches
            .iter()
            .find(|branch| branch.branch == attempt.branch)
            .and_then(|branch| branch.span_id_of(attempt.attempt))
        {
            context = context.attempt_span(span);
        }
    }
    match reported {
        PayloadResult::Response(payload) => {
            log_payload(&context, PayloadLine::Response, payload.len(), || {
                rendered(contract.response.message(), payload)
            });
        }
        PayloadResult::AppError {
            r#type, payload, ..
        } => {
            log_payload(&context, PayloadLine::DeclaredError, payload.len(), || {
                contract.pool.get_message_by_name(r#type).map_or_else(
                    || {
                        format!(
                            "[a payload of {} bytes of an error type this contract does not have]",
                            payload.len()
                        )
                    },
                    |descriptor| rendered(&descriptor, payload),
                )
            });
        }
    }
}

/// The outcome of an attempt whose result the policy may retry: a declared error the handler marked retryable,
/// or a failure, which includes an acknowledgement of a cancel. A response and a declared error that is final
/// are never retried. An acknowledgement of a cancel the attempt was stopping for is answered final by the retry
/// rule itself, whose pending outcome or cancel it finds in the record.
fn retryable_outcome(result: &AttemptResult) -> Option<Outcome> {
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
        AttemptResult::Cancelled => Some(Outcome {
            code: OutcomeCode::ResponderFailed.into(),
            detail_code: UNREQUESTED_CANCEL.to_owned(),
            ..Outcome::default()
        }),
        AttemptResult::Ok { .. } | AttemptResult::AppError { .. } => None,
    }
}

const UNREQUESTED_CANCEL: &str = "UNREQUESTED_CANCEL";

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
    record
        .branches
        .iter()
        .find(|branch| branch.branch == attempt.branch)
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
    retries: &RetryTimers,
) -> Result<Made, ResultRefused> {
    let completion = backend
        .complete(attempt, result, next)
        .await
        .map_err(ResultRefused::Backend)?;
    retries.after_completion(attempt, &completion);
    match completion {
        Completion::Accepted { moved, .. } => Ok(moved.made),
        Completion::AlreadyCompleted => Err(ResultRefused::AlreadyCompleted),
        Completion::Gone => Err(ResultRefused::UnknownAttempt),
    }
}

#[cfg(test)]
#[path = "completion_test.rs"]
mod completion_test;
