use std::collections::BTreeMap;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::BackendError;
use ostrel_backend::types::{
    AttemptRecord, BranchRecord, CallRecord, CallState, DispatchSpec, Invocation, NewCall, Target,
};
use ostrel_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, GroupName, Ts};
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::call_snapshot::{CallSnapshot, CallSnapshotError};
use super::queues::QueuedInvocation;
use crate::error::{MemoryBackendError, UnsupportedFeature};

/// Call records with their branches and attempts. Every call is unicast: Broadcast is refused at admission.
#[derive(Debug, Default)]
pub(crate) struct CallsState {
    calls: BTreeMap<CallId, StoredCall>,
}

#[derive(Debug)]
struct StoredCall {
    /// What the call was admitted with, which a replayed `admit` must repeat exactly.
    admitted: NewCall,
    snapshot: CallSnapshot,
    /// The call's record without its branches: a unicast call's one branch is `branch`.
    record: CallRecord,
    branch: BranchRecord,
    /// The group whose queue holds the call's invocation while it is queued.
    queued_in: Option<GroupName>,
}

impl StoredCall {
    fn new(admitted: NewCall, snapshot: CallSnapshot, now: Ts) -> Self {
        let record = CallRecord {
            init: admitted.record.clone(),
            dedup: None,
            admitted_at: now,
            deadline: admitted.deadline,
            wait_until: None,
            state: CallState::Admitted,
            cancel: None,
            collect: None,
            branches: Vec::new(),
            decided_outcome: None,
            progress: None,
            outcome: None,
            expires_at: None,
        };
        let branch = BranchRecord {
            branch: Branch::Unicast,
            state: CallState::Admitted,
            current_attempt: AttemptNumber::FIRST,
            retries: 0,
            redeliveries: 0,
            pending_outcome: None,
            outcome: None,
            attempts: Vec::new(),
        };
        Self {
            admitted,
            snapshot,
            record,
            branch,
            queued_in: None,
        }
    }

    fn record(&self) -> CallRecord {
        CallRecord {
            branches: vec![self.branch.clone()],
            ..self.record.clone()
        }
    }

    fn set_state(&mut self, state: CallState) {
        self.record.state = state;
        self.branch.state = state;
    }

    fn current_attempt(&self) -> AttemptRef {
        AttemptRef {
            call_id: self.admitted.call_id,
            branch: Branch::Unicast,
            attempt: self.branch.current_attempt,
        }
    }
}

/// Whether `admit` created the call or found it admitted already with the same request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admitted {
    New,
    Replayed,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AdmitCallError {
    #[error("call {call_id} is already admitted as another call")]
    Reused { call_id: CallId },
    #[error(transparent)]
    Snapshot(#[from] CallSnapshotError),
}

impl From<AdmitCallError> for BackendError {
    fn from(error: AdmitCallError) -> Self {
        match error {
            AdmitCallError::Reused { .. } => Self::Conflict {
                detail: error.to_string(),
            },
            AdmitCallError::Snapshot(snapshot) => snapshot.into(),
        }
    }
}

/// Why a dispatch cannot apply to a unicast call, whatever the call's state.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum QueueCallError {
    #[error("call {call_id} is unicast: it has no Broadcast target")]
    BroadcastTarget { call_id: CallId },
    #[error("call {call_id} is unicast: it has no branch {branch}")]
    BroadcastBranch { call_id: CallId, branch: Branch },
    #[error("call {call_id} is unicast: it takes no Collect Policy")]
    Collect { call_id: CallId },
    #[error("call {call_id} needs {feature}, which the memory backend does not support yet")]
    Unsupported {
        call_id: CallId,
        feature: UnsupportedFeature,
    },
}

impl From<QueueCallError> for BackendError {
    fn from(error: QueueCallError) -> Self {
        match error {
            QueueCallError::Unsupported { feature, .. } => {
                MemoryBackendError::Unsupported { feature }.into()
            }
            QueueCallError::BroadcastTarget { .. }
            | QueueCallError::BroadcastBranch { .. }
            | QueueCallError::Collect { .. } => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

/// A claimed attempt's invocation, with the attempt timers its call's policy sets.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StartedAttempt {
    pub(crate) invocation: Invocation,
    pub(crate) attempt_timeout: Option<Duration>,
    pub(crate) progress_interval: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeadlineCompletion {
    /// Unknown, completed, or its deadline has not come by Backend time.
    Stale,
    /// A claimed attempt is live: the deadline stops it rather than completing the call.
    AttemptRunning,
    /// Completed `DEADLINE_EXCEEDED`; the invocation it had queued must be deleted.
    Completed { queued: Option<QueuedInvocation> },
}

impl CallsState {
    pub(crate) fn admit(&mut self, call: NewCall, now: Ts) -> Result<Admitted, AdmitCallError> {
        if let Some(stored) = self.calls.get(&call.call_id) {
            return if stored.admitted == call {
                Ok(Admitted::Replayed)
            } else {
                Err(AdmitCallError::Reused {
                    call_id: call.call_id,
                })
            };
        }
        let snapshot = CallSnapshot::parse(&call)?;
        self.calls
            .insert(call.call_id, StoredCall::new(call, snapshot, now));
        Ok(Admitted::New)
    }

    pub(crate) fn record(&self, call_id: &CallId) -> Option<CallRecord> {
        self.calls.get(call_id).map(StoredCall::record)
    }

    /// Moves an `ADMITTED` call to `QUEUED` at the dispatched attempt and returns the invocation to enqueue; any
    /// other call is stale. Calls reach `WAITING` and `BACKOFF` only by waiting and retrying, which this Backend
    /// does not support, so only `ADMITTED` calls are dispatchable.
    pub(crate) fn queue(
        &mut self,
        call_id: &CallId,
        spec: &DispatchSpec,
    ) -> Result<Option<QueuedInvocation>, QueueCallError> {
        let group = unicast_group(*call_id, spec)?;
        let Some(stored) = self
            .calls
            .get_mut(call_id)
            .filter(|stored| stored.record.state == CallState::Admitted)
        else {
            return Ok(None);
        };
        stored.branch.current_attempt = spec.attempt;
        stored.set_state(CallState::Queued);
        stored.queued_in = Some(group.clone());
        Ok(Some(QueuedInvocation {
            op: stored.admitted.op.clone(),
            group,
            attempt_ref: stored.current_attempt(),
        }))
    }

    /// Records the claimed attempt and moves its call to `RUNNING`; `None` unless the attempt is the current one
    /// of a `QUEUED` call.
    pub(crate) fn start_attempt(
        &mut self,
        attempt_ref: &AttemptRef,
        attempt: AttemptRecord,
    ) -> Option<StartedAttempt> {
        let stored = self
            .calls
            .get_mut(&attempt_ref.call_id)
            .filter(|stored| stored.record.state == CallState::Queued)
            .filter(|stored| stored.current_attempt() == *attempt_ref)?;
        let invocation = invocation(stored, attempt_ref, attempt.lease_expires_at);
        stored.queued_in = None;
        stored.set_state(CallState::Running);
        stored.branch.attempts.push(attempt);
        Some(StartedAttempt {
            invocation,
            attempt_timeout: stored.snapshot.attempt_timeout,
            progress_interval: stored.snapshot.progress_interval,
        })
    }

    /// Completes a call without a claimed attempt `DEADLINE_EXCEEDED` once Backend time has reached its deadline.
    pub(crate) fn complete_at_deadline(&mut self, call_id: &CallId, now: Ts) -> DeadlineCompletion {
        let Some(stored) = self
            .calls
            .get_mut(call_id)
            .filter(|stored| now >= stored.record.deadline)
        else {
            return DeadlineCompletion::Stale;
        };
        match stored.record.state {
            CallState::Completed => DeadlineCompletion::Stale,
            CallState::Running => DeadlineCompletion::AttemptRunning,
            CallState::Admitted | CallState::Waiting | CallState::Queued | CallState::Backoff => {
                let queued = stored.queued_in.take().map(|group| QueuedInvocation {
                    op: stored.admitted.op.clone(),
                    group,
                    attempt_ref: stored.current_attempt(),
                });
                let outcome = deadline_exceeded(stored);
                stored.set_state(CallState::Completed);
                stored.branch.outcome = Some(outcome.clone());
                stored.record.outcome = Some(outcome);
                DeadlineCompletion::Completed { queued }
            }
        }
    }
}

/// The group a dispatch queues a unicast call for, or why the dispatch cannot apply to one.
fn unicast_group(call_id: CallId, spec: &DispatchSpec) -> Result<GroupName, QueueCallError> {
    let unsupported = |feature| QueueCallError::Unsupported { call_id, feature };
    if spec.avoid_session.is_some() {
        return Err(unsupported(UnsupportedFeature::AvoidSession));
    }
    if spec.collect.is_some() {
        return Err(QueueCallError::Collect { call_id });
    }
    match &spec.target {
        Target::Group {
            branch: Branch::Unicast,
            group,
        } => Ok(group.clone()),
        Target::Group { branch, .. } => Err(QueueCallError::BroadcastBranch {
            call_id,
            branch: branch.clone(),
        }),
        Target::Broadcast { .. } => Err(QueueCallError::BroadcastTarget { call_id }),
        Target::Unassigned { .. } => Err(unsupported(UnsupportedFeature::UnassignedQueue)),
    }
}

fn invocation(stored: &StoredCall, attempt_ref: &AttemptRef, lease_expires_at: Ts) -> Invocation {
    let record = &stored.admitted.record;
    Invocation {
        attempt_ref: attempt_ref.clone(),
        op: stored.admitted.op.clone(),
        revision: stored.snapshot.revision,
        exchange_pattern: stored.snapshot.exchange_pattern,
        deadline: stored.admitted.deadline,
        idempotency_key: stored.snapshot.idempotency_key.clone(),
        payload: Bytes::from(record.request.clone()),
        metadata: Bytes::from(record.metadata.clone()),
        forward: Bytes::from(record.forward.clone()),
        trace: record.trace.clone().unwrap_or_default(),
        lease_expires_at,
    }
}

/// `DEADLINE_EXCEEDED` for a call no attempt of which was claimed, so nothing of it ran.
fn deadline_exceeded(stored: &StoredCall) -> Outcome {
    let branch = &stored.branch;
    Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        executed: Executed::No.into(),
        attempts: attempts_made(branch.state, branch.current_attempt),
        call_id: stored.admitted.call_id.to_string(),
        ..Outcome::default()
    }
}

/// How many attempts a branch has made: none before its first dispatch, else up to its current attempt, as an
/// attempt that was dispatched but never claimed still ended with an outcome of its own.
fn attempts_made(state: CallState, current_attempt: AttemptNumber) -> u32 {
    match state {
        CallState::Admitted | CallState::Waiting => 0,
        CallState::Queued | CallState::Running | CallState::Backoff | CallState::Completed => {
            current_attempt.get()
        }
    }
}

#[cfg(test)]
#[path = "calls_test.rs"]
mod calls_test;
