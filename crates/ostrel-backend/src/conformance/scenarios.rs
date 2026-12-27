use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use bytes::Bytes;
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, Executed, Outcome, OutcomeCode};
use ostrel_values::{NodeId, Ts};
use prost::Message as _;

use super::samples::{
    RESULT_RETENTION, claim_request, dispatch_to, group, later, new_call, registration, session,
    unicast_attempt,
};
use super::{ConformanceError, ConformanceFixture, FaultyBackend};
use crate::Backend;
use crate::types::{
    AppErrorBlob, AttemptRecord, AttemptResult, BranchRecord, CallRecord, CallState, ClaimId,
    ClaimRequest, ExpiryKind, ExpirySubject, Invocation, NewCall, Registration, StoppingMark,
};

/// The group every scenario queues its calls for.
pub(crate) const GROUP: &str = "default";

/// How long the Claim TTL of every expiry claim in a scenario lasts.
pub(crate) const CLAIM_TTL: Duration = Duration::from_secs(30);

/// Admits `call` at the current Backend time and queues it for [`GROUP`] until its deadline.
pub(crate) async fn queue<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
) -> Result<(), ConformanceError> {
    backend.admit(call.clone()).await?;
    backend
        .dispatch(&call.call_id, dispatch_to(&group(GROUP), call.deadline()))
        .await?;
    Ok(())
}

/// Admits a new call of `op` at the current Backend time and queues it for `group` until its deadline.
pub(crate) async fn queued_call<B: Backend>(
    backend: &FaultyBackend<B>,
    op: &OpId,
    group: &str,
) -> Result<NewCall, ConformanceError> {
    let call = new_call(op, backend.now().await?);
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call.call_id,
            dispatch_to(&super::samples::group(group), call.deadline()),
        )
        .await?;
    Ok(call)
}

/// A call whose first attempt a responder has claimed.
pub(crate) struct Running {
    pub(crate) call: NewCall,
    pub(crate) responder: Registration,
    pub(crate) invocation: Invocation,
}

impl Running {
    pub(crate) fn call_id(&self) -> CallId {
        self.call.call_id
    }

    pub(crate) fn attempt(&self) -> AttemptRef {
        unicast_attempt(self.call.call_id, 1)
    }

    /// The claim that handed out the invocation, as its node sends it again after a lost reply.
    pub(crate) fn claim(&self) -> ClaimRequest {
        claim_request(&self.responder, &claim_id_of(self.call.call_id), 1)
    }
}

fn claim_id_of(call_id: CallId) -> String {
    format!("claim-of-{call_id}")
}

/// Queues `call` and has a new responder of its op in [`GROUP`], on a node of its own, claim it.
pub(crate) async fn run<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: NewCall,
) -> Result<Running, ConformanceError> {
    let backend = fixture.backend();
    let responder = registration(
        &session("responder-session"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&call.op),
    );
    backend.register(responder.clone()).await?;
    queue(backend, &call).await?;
    let mut claimed = backend
        .claim_invocations(claim_request(&responder, &claim_id_of(call.call_id), 1))
        .await?;
    let invocation = claimed.invocations.pop().ok_or(ConformanceError::Setup {
        what: "the responder claims the queued call",
    })?;
    Ok(Running {
        call,
        responder,
        invocation,
    })
}

/// A new call of `op` admitted at the current Backend time, with `stop_grace` stored on it.
pub(crate) async fn call_with_stop_grace<B: Backend>(
    backend: &FaultyBackend<B>,
    op: &OpId,
    stop_grace: Duration,
) -> Result<NewCall, ConformanceError> {
    let mut call = new_call(op, backend.now().await?);
    call.record.stop_grace_ms = u64::try_from(stop_grace.as_millis()).unwrap_or(u64::MAX);
    Ok(call)
}

/// A new call of `op` admitted at the current Backend time, with the attempt timers given in milliseconds.
#[expect(
    clippy::expect_used,
    reason = "a sample call always has a policy snapshot"
)]
pub(crate) async fn call_with_timers<B: Backend>(
    backend: &FaultyBackend<B>,
    op: &OpId,
    attempt_timeout_ms: Option<u64>,
    progress_interval_ms: Option<u64>,
) -> Result<NewCall, ConformanceError> {
    let mut call = new_call(op, backend.now().await?);
    let policy = call
        .record
        .policy
        .as_mut()
        .expect("a sample call always has a policy snapshot");
    policy.attempt_timeout_ms = attempt_timeout_ms;
    policy.progress_interval_ms = progress_interval_ms;
    Ok(call)
}

/// An outcome as the Backend stores it for a call: its code and details, with the call's id, the attempts it
/// made and whether it executed.
pub(crate) fn call_outcome(
    call_id: CallId,
    code: OutcomeCode,
    executed: Executed,
    attempts: u32,
) -> Outcome {
    Outcome {
        code: code.into(),
        executed: executed.into(),
        attempts,
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

/// `outcome` with a detail code.
pub(crate) fn with_detail_code(outcome: Outcome, detail_code: &str) -> Outcome {
    Outcome {
        detail_code: detail_code.to_owned(),
        ..outcome
    }
}

/// An outcome as the Backend stores it for one attempt: its code, details and whether the attempt executed.
pub(crate) fn attempt_outcome(code: OutcomeCode, executed: Executed) -> Outcome {
    Outcome {
        code: code.into(),
        executed: executed.into(),
        ..Outcome::default()
    }
}

/// An outcome the core decided, as it passes it to the Backend: only its code and details.
pub(crate) fn decided(code: OutcomeCode, detail_code: &str) -> Outcome {
    Outcome {
        code: code.into(),
        detail_code: detail_code.to_owned(),
        ..Outcome::default()
    }
}

pub(crate) fn ok_result(text: &str) -> AttemptResult {
    AttemptResult::Ok {
        result: Bytes::copy_from_slice(text.as_bytes()),
    }
}

/// The declared error every sample handler returns. Its payload stands for an enveloped one: the Backend never
/// reads it.
pub(crate) fn declared_error(retryable: bool) -> AppError {
    AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: b"enveloped out-of-stock details".to_vec(),
        retryable,
        message: "out of stock".to_owned(),
    }
}

/// A result with [`declared_error`], encoded as the node passes it.
pub(crate) fn app_error(retryable: bool) -> AttemptResult {
    AttemptResult::AppError {
        err: AppErrorBlob(Bytes::from(declared_error(retryable).encode_to_vec())),
        retryable,
    }
}

/// `outcome` carrying [`declared_error`].
pub(crate) fn with_declared_error(outcome: Outcome, retryable: bool) -> Outcome {
    Outcome {
        app_error: Some(declared_error(retryable)),
        ..outcome
    }
}

/// The outcome of a call, built from its id.
pub(crate) type CallOutcome = fn(CallId) -> Outcome;

/// `running` once its last live attempt ended at `ended_at` with `attempt_ended` and the call completed with
/// `outcome`: no pending outcome is left, the attempts keep their stopping marks, and the call expires once it
/// has kept its result for [`RESULT_RETENTION`].
pub(crate) fn completed_record(
    running: &CallRecord,
    outcome: &Outcome,
    attempt_ended: &Outcome,
    ended_at: Ts,
) -> CallRecord {
    CallRecord {
        state: CallState::Completed,
        outcome: Some(outcome.clone()),
        branches: running
            .branches
            .iter()
            .map(|branch| BranchRecord {
                scheduled_retries: Vec::new(),
                state: CallState::Completed,
                pending_outcome: None,
                outcome: Some(outcome.clone()),
                attempts: branch
                    .attempts
                    .iter()
                    .map(|attempt| AttemptRecord {
                        redelivered: false,
                        outcome: Some(attempt_ended.clone()),
                        ended_at: Some(ended_at),
                        ..attempt.clone()
                    })
                    .collect(),
                ..branch.clone()
            })
            .collect(),
        expires_at: Some(later(ended_at, RESULT_RETENTION)),
        ..running.clone()
    }
}

/// `running` with its attempts stopping for `reason` since `since` and `pending` as the pending outcome.
pub(crate) fn stopping_record(
    running: &CallRecord,
    pending: &Outcome,
    reason: &str,
    since: Ts,
) -> CallRecord {
    CallRecord {
        branches: running
            .branches
            .iter()
            .map(|branch| BranchRecord {
                scheduled_retries: Vec::new(),
                pending_outcome: Some(pending.clone()),
                attempts: branch
                    .attempts
                    .iter()
                    .map(|attempt| AttemptRecord {
                        redelivered: false,
                        stopping: Some(StoppingMark {
                            reason: reason.to_owned(),
                            since,
                        }),
                        ..attempt.clone()
                    })
                    .collect(),
                ..branch.clone()
            })
            .collect(),
        ..running.clone()
    }
}

/// The call's record, failing the test if the call is unknown.
pub(crate) async fn record_of<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
) -> Result<CallRecord, ConformanceError> {
    backend.call(call_id).await?.ok_or(ConformanceError::Setup {
        what: "the call has a record",
    })
}

/// The expiry entries about `call_id` or its attempts that are due at `at`, of every kind, with the clock moved
/// there.
pub(crate) async fn entries_due_for<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call_id: CallId,
    at: Ts,
) -> Result<Vec<(ExpiryKind, ExpirySubject)>, ConformanceError> {
    fixture.clock().set(at)?;
    let mut due = Vec::new();
    for kind in ExpiryKind::ALL {
        for expired in fixture
            .backend()
            .claim_expired(ClaimId::generate(), kind, 100, CLAIM_TTL)
            .await?
        {
            if subject_call(expired.subject()) == Some(call_id) {
                due.push((expired.kind(), expired.subject().clone()));
            }
        }
    }
    Ok(due)
}

fn subject_call(subject: &ExpirySubject) -> Option<CallId> {
    match subject {
        ExpirySubject::Call(call_id) | ExpirySubject::Branch { call_id, .. } => Some(*call_id),
        ExpirySubject::Attempt(attempt) => Some(attempt.call_id),
        ExpirySubject::Node(_) => None,
    }
}

/// A time far enough after `call`'s deadline that every entry it could have is due.
pub(crate) fn long_after_deadline(call: &NewCall) -> Ts {
    later(call.deadline(), Duration::from_secs(3600))
}
