use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::ops::Bound;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::BackendError;
use ostrel_backend::types::{
    AttemptRecord, CallFilter, CallRecord, CallRecordError, CallState, CallSummary, Cursor,
    DispatchSpec, Invocation, Moved, NewCall, Page, Paged, StoredResult, Target,
};
use ostrel_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, GroupName, Ts};
use ostrel_proto::ostrel::gateway::v1::OutcomeCode;

use super::call_snapshot::{CallSnapshot, CallSnapshotError};
use super::dedup::Settlement;
use super::outcomes::of_code;
use super::queues::QueuedInvocation;
use super::stored_call::{Observed, StoredCall};
use super::sweep::{batch_size, count};
use crate::error::{MemoryBackendError, UnsupportedFeature};

/// Call records with their branches and attempts. Every call is unicast: Broadcast is refused at admission.
#[derive(Debug, Default)]
pub(crate) struct CallsState {
    calls: BTreeMap<CallId, StoredCall>,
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
            AdmitCallError::Snapshot(CallRecordError::Unsupported { feature, .. }) => {
                MemoryBackendError::Unsupported { feature }.into()
            }
            AdmitCallError::Snapshot(error) => error.into(),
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

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ListCallsError {
    #[error("the calls listing did not hand out cursor {cursor}")]
    ForeignCursor { cursor: Cursor },
}

impl From<ListCallsError> for BackendError {
    fn from(error: ListCallsError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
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
    /// Whether `call` was admitted already, with the same values; an error if its call id was admitted for another
    /// call. An expired call no longer holds its call id.
    pub(crate) fn is_replay(&self, call: &NewCall, now: Ts) -> Result<bool, AdmitCallError> {
        match self.live(&call.call_id, now) {
            None => Ok(false),
            Some(stored) if *stored.admitted() == *call => Ok(true),
            Some(_) => Err(AdmitCallError::Reused {
                call_id: call.call_id,
            }),
        }
    }

    /// Whether the call still holds the concurrency slots it took: it exists and is not terminal.
    pub(crate) fn holds_slot(&self, call_id: &CallId, now: Ts) -> bool {
        self.live(call_id, now)
            .is_some_and(|stored| !stored.state().is_terminal())
    }

    /// What the completion of the call did to the Dedup Record it claimed, whether or not the call has expired.
    pub(crate) fn dedup_settlement(&self, call_id: &CallId) -> Option<Settlement> {
        self.calls.get(call_id)?.dedup_settlement()
    }

    /// An expired call no longer holds its call id, which is admitted as a new call.
    pub(crate) fn admit(&mut self, call: NewCall, now: Ts) -> Result<Admitted, AdmitCallError> {
        if self.is_replay(&call, now)? {
            return Ok(Admitted::Replayed);
        }
        let snapshot = CallSnapshot::parse(&call)?;
        self.calls
            .insert(call.call_id, StoredCall::new(call, snapshot, now));
        Ok(Admitted::New)
    }

    /// Where the call and its attempts are, whether or not it has expired: the starting point of a transition
    /// whose effect on them `moved_since` reports.
    pub(crate) fn observe(&self, call_id: &CallId) -> Option<Observed> {
        self.calls.get(call_id).map(StoredCall::observe)
    }

    /// What a transition made of the call since `before`; `None` if the call was absent before it or is gone.
    pub(crate) fn moved_since(&self, call_id: &CallId, before: Option<&Observed>) -> Option<Moved> {
        let stored = self.calls.get(call_id)?;
        Some(stored.moved_since(before?))
    }

    pub(crate) fn record(&self, call_id: &CallId, now: Ts) -> Option<CallRecord> {
        self.live(call_id, now).map(StoredCall::record)
    }

    pub(crate) fn result(&self, call_id: &CallId, now: Ts) -> Option<StoredResult> {
        self.live(call_id, now).and_then(StoredCall::result)
    }

    /// The calls matching every field of `filter`, by call id, skipping expired ones. A page's cursor is the call
    /// id of its last item; any call id is a position to resume after.
    pub(crate) fn list(
        &self,
        filter: &CallFilter,
        page: &Page,
        now: Ts,
    ) -> Result<Paged<CallSummary>, ListCallsError> {
        let start = match &page.after {
            Some(cursor) => Bound::Excluded(parse_cursor(cursor)?),
            None => Bound::Unbounded,
        };
        let mut matching = self
            .calls
            .range((start, Bound::Unbounded))
            .map(|(_, stored)| stored)
            .filter(|stored| !stored.is_expired(now))
            .map(StoredCall::summary)
            .filter(|summary| matches(filter, summary));
        let items: Vec<CallSummary> = matching.by_ref().take(batch_size(page.limit)).collect();
        let next = matching
            .next()
            .and(items.last())
            .map(|last| cursor_after(last.call_id));
        Ok(Paged { items, next })
    }

    /// The call, unless it has expired by `now`: every read treats an expired call as absent.
    fn live(&self, call_id: &CallId, now: Ts) -> Option<&StoredCall> {
        self.calls
            .get(call_id)
            .filter(|stored| !stored.is_expired(now))
    }

    pub(crate) fn get_mut(&mut self, call_id: &CallId, now: Ts) -> Option<&mut StoredCall> {
        self.calls
            .get_mut(call_id)
            .filter(|stored| !stored.is_expired(now))
    }

    /// Removes up to `batch` calls that have expired by `now`; how many it removed.
    pub(crate) fn sweep(&mut self, now: Ts, batch: NonZeroU32) -> u64 {
        let expired: Vec<CallId> = self
            .calls
            .iter()
            .filter(|(_, stored)| stored.is_expired(now))
            .map(|(call_id, _)| *call_id)
            .take(batch_size(batch))
            .collect();
        for call_id in &expired {
            self.calls.remove(call_id);
        }
        count(expired.len())
    }

    /// Drops the results of up to `batch` calls that have expired by `now` and still keep one; how many it
    /// dropped. The calls themselves stay until a calls sweep.
    pub(crate) fn sweep_results(&mut self, now: Ts, batch: NonZeroU32) -> u64 {
        let mut dropped = 0;
        for stored in self
            .calls
            .values_mut()
            .filter(|stored| stored.is_expired(now))
        {
            if dropped == batch_size(batch) {
                break;
            }
            if stored.drop_result() {
                dropped += 1;
            }
        }
        count(dropped)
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
        Ok(self
            .calls
            .get_mut(call_id)
            .filter(|stored| stored.state() == CallState::Admitted)
            .map(|stored| stored.queue(spec.attempt, group, spec.queue_expires_at)))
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
            .filter(|stored| stored.state() == CallState::Queued)
            .filter(|stored| stored.current_attempt() == *attempt_ref)?;
        let invocation = invocation(stored, attempt_ref, attempt.lease_expires_at);
        stored.start(attempt);
        Some(StartedAttempt {
            invocation,
            attempt_timeout: stored.snapshot().attempt_timeout,
            progress_interval: stored.snapshot().progress_interval,
        })
    }

    /// Completes a call without a claimed attempt `DEADLINE_EXCEEDED` once Backend time has reached its deadline.
    pub(crate) fn complete_at_deadline(&mut self, call_id: &CallId, now: Ts) -> DeadlineCompletion {
        let Some(stored) = self
            .get_mut(call_id, now)
            .filter(|stored| now >= stored.admitted().deadline)
        else {
            return DeadlineCompletion::Stale;
        };
        match stored.state() {
            CallState::Completed => DeadlineCompletion::Stale,
            CallState::Running => DeadlineCompletion::AttemptRunning,
            CallState::Admitted | CallState::Waiting | CallState::Queued | CallState::Backoff => {
                let (_outcome, effects) =
                    stored.complete_unclaimed(&of_code(OutcomeCode::DeadlineExceeded), now);
                DeadlineCompletion::Completed {
                    queued: effects.dequeued,
                }
            }
        }
    }
}

fn matches(filter: &CallFilter, summary: &CallSummary) -> bool {
    filter.op.as_ref().is_none_or(|op| summary.op == *op)
        && filter
            .client_id
            .as_ref()
            .is_none_or(|client_id| summary.client_id == *client_id)
        && filter
            .tenant
            .as_ref()
            .is_none_or(|tenant| summary.tenant == *tenant)
        && filter
            .state
            .is_none_or(|state| state.matches(summary.state))
}

fn parse_cursor(cursor: &Cursor) -> Result<CallId, ListCallsError> {
    cursor
        .as_str()
        .parse()
        .map_err(|_not_a_call_id| ListCallsError::ForeignCursor {
            cursor: cursor.clone(),
        })
}

#[expect(
    clippy::expect_used,
    reason = "a call id is never empty text, so it is always a valid cursor"
)]
fn cursor_after(call_id: CallId) -> Cursor {
    Cursor::try_from(call_id.to_string()).expect("a call id is never empty")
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
    let admitted = stored.admitted();
    let snapshot = stored.snapshot();
    let record = &admitted.record;
    Invocation {
        attempt_ref: attempt_ref.clone(),
        op: admitted.op.clone(),
        revision: snapshot.revision,
        exchange_pattern: snapshot.exchange_pattern,
        deadline: admitted.deadline,
        idempotency_key: snapshot.idempotency_key.clone(),
        payload: Bytes::from(record.request.clone()),
        metadata: Bytes::from(record.metadata.clone()),
        forward: Bytes::from(record.forward.clone()),
        trace: record.trace.clone().unwrap_or_default(),
        lease_expires_at,
    }
}

/// How many attempts a branch has made: none before its first dispatch, else up to its current attempt, as an
/// attempt that was dispatched but never claimed still ended with an outcome of its own.
pub(super) fn attempts_made(state: CallState, current_attempt: AttemptNumber) -> u32 {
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
