use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::ops::Bound;
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::BackendError;
use ostrel_backend::types::{
    AttemptRecord, BranchTarget, CallFilter, CallRecord, CallState, CallSummary, CollectRule,
    Cursor, DispatchSpec, ForwardedToken, Invocation, LiveCallLook, Moved, NewCall, Page, Paged,
    QueueGroup, SpanId, StoredResult, Target, TtlError, check_time_range,
};
use ostrel_gateway_proto::identifiers::{AttemptRef, Branch, CallId, GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, ExchangePattern, OutcomeCode};
use ostrel_values::Ts;

use super::call_effects::CallEffects;
use super::call_snapshot::{CallSnapshot, CallSnapshotError};
use super::dedup::Settlement;
use super::outcomes::of_code;
use super::queues::QueuedInvocation;
use super::stored::{Seen, Stored};
use super::stored_call::StoredCall;
use super::sweep::{batch_size, count};
use super::time::due_after;

/// Call records with their branches and attempts: a unicast call is a call of one branch, a Broadcast one of a
/// branch per group.
#[derive(Debug, Default)]
pub(crate) struct CallsState {
    calls: BTreeMap<CallId, Stored>,
    #[cfg(test)]
    group_place_checks: std::cell::RefCell<Vec<AttemptRef>>,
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
            AdmitCallError::Snapshot(error) => error.into(),
        }
    }
}

/// Why a dispatch cannot apply to a call, whatever the call's state.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum QueueCallError {
    #[error("call {call_id} is a Broadcast: it takes a Broadcast target or one of its branches")]
    UnicastTarget { call_id: CallId },
    #[error("call {call_id} is a Broadcast: it has no unassigned queue")]
    UnassignedTarget { call_id: CallId },
    #[error("a Broadcast of call {call_id} needs a Collect Policy")]
    NoCollect { call_id: CallId },
    #[error("a Broadcast of call {call_id} has no group")]
    NoGroups { call_id: CallId },
    #[error("a Broadcast of call {call_id} names group {group} twice")]
    RepeatedGroup { call_id: CallId, group: GroupName },
    #[error("a quorum of {quorum} cannot be reached by the {branches} branches of call {call_id}")]
    QuorumAboveBranches {
        call_id: CallId,
        quorum: u32,
        branches: usize,
    },
    #[error("call {call_id} has no branch {branch}")]
    NoSuchBranch { call_id: CallId, branch: Branch },
    #[error("branch {branch} of call {call_id} is retried in group {group}, not its own")]
    BranchOfOtherGroup {
        call_id: CallId,
        branch: Branch,
        group: GroupName,
    },
    #[error("a branch of call {call_id} takes no Collect Policy")]
    CollectOnBranch { call_id: CallId },
    #[error("call {call_id} is unicast: it has no Broadcast target")]
    BroadcastTarget { call_id: CallId },
    #[error(
        "a Broadcast of call {call_id} dispatches to every group and takes no instance preference"
    )]
    PreferenceOnBroadcast { call_id: CallId },
    #[error("call {call_id} is unicast: it has no branch {branch}")]
    BroadcastBranch { call_id: CallId, branch: Branch },
    #[error("call {call_id} is unicast: it takes no Collect Policy")]
    Collect { call_id: CallId },
    #[error(
        "the queue expiry {queue_expires_at} of call {call_id} is beyond the backend time range"
    )]
    QueueExpiryBeyondRange {
        call_id: CallId,
        queue_expires_at: Ts,
    },
    #[error("the instance preference of call {call_id} cannot wait: {source}")]
    PreferenceWait { call_id: CallId, source: TtlError },
}

impl From<QueueCallError> for BackendError {
    fn from(error: QueueCallError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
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
    /// How long the call may go without an item, from its policy; none for no stream or no limit.
    pub(crate) stream_idle_timeout: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeadlineCompletion {
    /// Unknown, completed, or its deadline has not come by Backend time.
    Stale,
    /// A claimed attempt is live: the deadline stops it rather than completing the call.
    AttemptRunning,
    /// Completed `DEADLINE_EXCEEDED`, with what the completion releases.
    Completed { effects: Box<CallEffects> },
}

impl CallsState {
    /// The admission time and the deadline of `call` if it was admitted already, with the same values; an error if
    /// its call id was admitted for another call. An expired call no longer holds its call id.
    pub(crate) fn replayed_times(
        &self,
        call: &NewCall,
        now: Ts,
    ) -> Result<Option<(Ts, Ts)>, AdmitCallError> {
        match self.live(&call.call_id, now) {
            None => Ok(None),
            Some(stored) if stored.admitted().is_the_same_call_as(call) => {
                let record = stored.record();
                Ok(Some((record.admitted_at, record.deadline)))
            }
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

    /// Whether an attempt still holds its place in its group: its call exists, and the attempt has not ended and
    /// its lease has not passed.
    pub(crate) fn holds_group_place(&self, attempt_ref: &AttemptRef, now: Ts) -> bool {
        #[cfg(test)]
        self.group_place_checks
            .borrow_mut()
            .push(attempt_ref.clone());
        self.live(&attempt_ref.call_id, now)
            .and_then(|stored| stored.engine(&attempt_ref.branch))
            .is_some_and(|branch| branch.holds_group_place(attempt_ref, now))
    }

    /// The attempts [`Self::holds_group_place`] was asked about since the last call of this, in order.
    #[cfg(test)]
    pub(crate) fn take_group_place_checks(&self) -> Vec<AttemptRef> {
        std::mem::take(&mut self.group_place_checks.borrow_mut())
    }

    /// The token of the call an attempt belongs to as the call holds it now: none once the call has ended.
    pub(crate) fn forwarded_token_of(
        &self,
        attempt_ref: &AttemptRef,
        now: Ts,
    ) -> Option<ForwardedToken> {
        self.live(&attempt_ref.call_id, now)?
            .engine(&attempt_ref.branch)?
            .forwarded_token()
            .cloned()
    }

    /// How many attempts of the call's op its policy lets `group` run at once, if it limits it.
    pub(crate) fn group_limit(&self, call_id: &CallId, group: &GroupName) -> Option<NonZeroU32> {
        self.calls
            .get(call_id)?
            .snapshot()
            .group_limits
            .limit_of(group)
    }

    /// What the completion of the call did to the Dedup Record it claimed, whether or not the call has expired.
    pub(crate) fn dedup_settlement(&self, call_id: &CallId) -> Option<Settlement> {
        self.calls.get(call_id)?.dedup_settlement()
    }

    /// An expired call no longer holds its call id, which is admitted as a new call.
    pub(crate) fn admit(
        &mut self,
        call: NewCall,
        deadline: Ts,
        now: Ts,
    ) -> Result<Admitted, AdmitCallError> {
        if self.replayed_times(&call, now)?.is_some() {
            return Ok(Admitted::Replayed);
        }
        let snapshot = CallSnapshot::parse(&call)?;
        self.calls
            .insert(call.call_id, Stored::admit(call, snapshot, deadline, now));
        Ok(Admitted::New)
    }

    /// Where the call and its attempts are, whether or not it has expired: the starting point of a transition
    /// whose effect on them `moved_since` reports.
    pub(crate) fn observe(&self, call_id: &CallId) -> Option<Seen> {
        self.calls.get(call_id).map(Stored::observe)
    }

    /// What a transition made of the call since `before`; `None` if the call was absent before it or is gone.
    pub(crate) fn moved_since(&self, call_id: &CallId, before: Option<&Seen>) -> Option<Moved> {
        let stored = self.calls.get(call_id)?;
        Some(stored.moved_since(before?))
    }

    pub(crate) fn record(&self, call_id: &CallId, now: Ts) -> Option<CallRecord> {
        self.live(call_id, now).map(Stored::record)
    }

    pub(crate) fn result(&self, call_id: &CallId, now: Ts) -> Option<StoredResult> {
        self.live(call_id, now).and_then(Stored::result)
    }

    pub(crate) fn branch_results(
        &self,
        call_id: &CallId,
        excluded: &BTreeSet<String>,
        now: Ts,
    ) -> Option<Vec<BranchResult>> {
        self.live(call_id, now)
            .map(|stored| stored.branch_results(excluded))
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
            .map(Stored::summary)
            .filter(|summary| matches(filter, summary));
        let items: Vec<CallSummary> = matching.by_ref().take(batch_size(page.limit)).collect();
        let next = matching
            .next()
            .and(items.last())
            .map(|last| cursor_after(last.call_id));
        Ok(Paged { items, next })
    }

    /// One page of the look for a call of `op` that has not ended and has not expired: the calls of the op that have
    /// not ended, in call id order after `after`, are the members of the page, `limit` of them at most.
    pub(crate) fn look_for_live_call(
        &self,
        op: &OpId,
        after: Option<&CallId>,
        limit: usize,
        now: Ts,
    ) -> LiveCallLook {
        let start = after.map_or(Bound::Unbounded, |after| Bound::Excluded(*after));
        let mut members = self
            .calls
            .range((start, Bound::Unbounded))
            .filter(|(_, stored)| !stored.state().is_terminal() && stored.summary().op == *op);
        let mut last = None;
        for (call_id, stored) in members.by_ref().take(limit) {
            if !stored.is_expired(now) {
                return LiveCallLook::Found;
            }
            last = Some(*call_id);
        }
        match (members.next(), last) {
            (Some(_), Some(after)) => LiveCallLook::More { after },
            _ => LiveCallLook::Clear,
        }
    }

    /// The calls that have not ended and not expired, by op.
    pub(crate) fn in_flight_by_op(&self, now: Ts) -> BTreeMap<OpId, u64> {
        let mut counts = BTreeMap::new();
        for stored in self
            .calls
            .values()
            .filter(|stored| !stored.is_expired(now) && !stored.state().is_terminal())
        {
            *counts.entry(stored.summary().op).or_insert(0) += 1;
        }
        counts
    }

    /// The streaming calls that have not ended with a party on `node`: the node of the caller's stream, or the node
    /// a live attempt is leased to, by call id. The memory Backend keeps no index of them: a call holds each node
    /// it names for as long as it has not ended, so the answer is derived from the calls.
    pub(crate) fn streaming_calls_of(&self, node: &str, now: Ts) -> Vec<CallId> {
        self.calls
            .iter()
            .filter(|(_, stored)| !stored.is_expired(now) && !stored.state().is_terminal())
            .map(|(call_id, stored)| (call_id, stored.record()))
            .filter(|(_, record)| is_streaming(record) && holds_party_on(record, node))
            .map(|(call_id, _)| *call_id)
            .collect()
    }

    /// The call, unless it has expired by `now`: every read treats an expired call as absent.
    pub(crate) fn live(&self, call_id: &CallId, now: Ts) -> Option<&Stored> {
        self.calls
            .get(call_id)
            .filter(|stored| !stored.is_expired(now))
    }

    pub(crate) fn get_mut(&mut self, call_id: &CallId, now: Ts) -> Option<&mut Stored> {
        self.calls
            .get_mut(call_id)
            .filter(|stored| !stored.is_expired(now))
    }

    /// Drops the record of `call_id` without any of what its end does.
    pub(crate) fn lose(&mut self, call_id: &CallId) {
        self.calls.remove(call_id);
    }

    /// The end of the lease of an attempt that has not ended, whether or not its call has expired.
    pub(crate) fn live_lease(&self, attempt_ref: &AttemptRef) -> Option<Ts> {
        self.calls
            .get(&attempt_ref.call_id)?
            .engine(&attempt_ref.branch)?
            .live_lease(attempt_ref)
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

    /// Whether a dispatch is stale for Backend time alone: the call is at or past its deadline, which only the
    /// deadline handling decides, or the retry the dispatched branch waits for is not due yet.
    pub(crate) fn dispatch_is_untimely(
        &mut self,
        call_id: &CallId,
        spec: &DispatchSpec,
        now: Ts,
    ) -> bool {
        let Some(stored) = self.calls.get_mut(call_id) else {
            return false;
        };
        if now >= stored.deadline() {
            return true;
        }
        let branch = match &spec.target {
            Target::Group { branch, .. } => branch.clone(),
            Target::Broadcast { .. } | Target::Unassigned { .. } => Branch::Unicast,
        };
        match stored {
            Stored::Unicast(_) => stored
                .engine_mut(&branch)
                .is_some_and(|engine| engine.retry_is_pending(now)),
            Stored::Broadcast(broadcast) => broadcast.retry_is_pending(&branch, now),
        }
    }

    /// Moves an `ADMITTED` or `WAITING` call, or a `BACKOFF` call whose current attempt is the dispatched one, to
    /// `QUEUED` at the dispatched attempt and returns the invocation to enqueue; a Broadcast is given one
    /// invocation per branch, and a branch in `BACKOFF` its next attempt's. Any other call is stale.
    pub(crate) fn queue(
        &mut self,
        call_id: &CallId,
        spec: &DispatchSpec,
        now: Ts,
    ) -> Result<Option<Vec<QueuedInvocation>>, QueueCallError> {
        let Some(stored) = self.calls.get_mut(call_id) else {
            check_expiry(*call_id, spec)?;
            return Ok(None);
        };
        let plan = plan(stored, *call_id, spec)?;
        Ok(match (stored, plan) {
            (Stored::Unicast(stored), Plan::One { group, span_id }) => {
                stored.accepts_dispatch_of(spec.attempt).then(|| {
                    stored.dispatched_preferring(spec.prefer.clone());
                    vec![stored.queue(spec.attempt, group, spec.queue_expires_at, span_id, now)]
                })
            }
            (Stored::Broadcast(stored), Plan::Every { branches, rule }) => {
                stored.accepts_dispatch_of(spec.attempt).then(|| {
                    stored.dispatch(&branches, rule, spec.attempt, spec.queue_expires_at, now)
                })
            }
            (
                Stored::Broadcast(stored),
                Plan::Branch {
                    branch,
                    group,
                    span_id,
                },
            ) => stored
                .dispatch_branch(
                    &branch,
                    spec.attempt,
                    group,
                    spec.queue_expires_at,
                    span_id,
                    now,
                )
                .map(|invocation| vec![invocation]),
            (Stored::Unicast(_), Plan::Every { .. } | Plan::Branch { .. })
            | (Stored::Broadcast(_), Plan::One { .. }) => None,
        })
    }

    /// Records the claimed attempt and moves its branch to `RUNNING`; `None` unless the attempt is the current one
    /// of a `QUEUED` branch.
    pub(crate) fn start_attempt(
        &mut self,
        attempt_ref: &AttemptRef,
        attempt: impl FnOnce(SpanId) -> AttemptRecord,
    ) -> Option<StartedAttempt> {
        let branch = self
            .calls
            .get_mut(&attempt_ref.call_id)?
            .engine_mut(&attempt_ref.branch)
            .filter(|branch| branch.state() == CallState::Queued)
            .filter(|branch| branch.current_attempt() == *attempt_ref)?;
        let attempt = attempt(branch.span_id_of(attempt_ref.attempt)?);
        let invocation = invocation(branch, attempt_ref, &attempt);
        branch.start(attempt);
        Some(StartedAttempt {
            invocation,
            attempt_timeout: branch.snapshot().attempt_timeout,
            progress_interval: branch.snapshot().progress_interval,
            stream_idle_timeout: branch.snapshot().stream_idle_timeout,
        })
    }

    /// Completes a call without a claimed attempt `DEADLINE_EXCEEDED` once Backend time has reached its deadline.
    pub(crate) fn complete_at_deadline(&mut self, call_id: &CallId, now: Ts) -> DeadlineCompletion {
        let Some(stored) = self
            .get_mut(call_id, now)
            .filter(|stored| now >= stored.deadline())
        else {
            return DeadlineCompletion::Stale;
        };
        if stored.state() == CallState::Completed {
            return DeadlineCompletion::Stale;
        }
        let stored = match stored {
            Stored::Broadcast(broadcast) => {
                return broadcast
                    .at_deadline(now)
                    .map_or(DeadlineCompletion::Stale, |effects| {
                        DeadlineCompletion::Completed {
                            effects: Box::new(effects),
                        }
                    });
            }
            Stored::Unicast(stored) => stored,
        };
        if stored.has_live_attempt() {
            return DeadlineCompletion::AttemptRunning;
        }
        let (_outcome, effects) =
            stored.complete_unclaimed(&of_code(OutcomeCode::DeadlineExceeded), now);
        DeadlineCompletion::Completed {
            effects: Box::new(effects),
        }
    }
}

fn is_streaming(record: &CallRecord) -> bool {
    matches!(
        ExchangePattern::try_from(record.init.exchange_pattern),
        Ok(ExchangePattern::RequestStream
            | ExchangePattern::StreamRequest
            | ExchangePattern::Channel)
    )
}

fn holds_party_on(record: &CallRecord, node: &str) -> bool {
    record.init.caller_node == node
        || record
            .branches
            .iter()
            .flat_map(|branch| &branch.attempts)
            .any(|attempt| attempt.ended_at.is_none() && attempt.node_id.to_string() == node)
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
        && filter
            .since
            .is_none_or(|since| summary.admitted_at >= since)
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

/// What a dispatch asks of a call, once its target and Collect Policy are checked against the call.
enum Plan {
    One {
        group: QueueGroup,
        span_id: SpanId,
    },
    Every {
        branches: Vec<BranchTarget>,
        rule: CollectRule,
    },
    Branch {
        branch: Branch,
        group: GroupName,
        span_id: SpanId,
    },
}

fn plan(stored: &Stored, call_id: CallId, spec: &DispatchSpec) -> Result<Plan, QueueCallError> {
    match stored {
        Stored::Unicast(_) => {
            unicast_group(call_id, spec).map(|(group, span_id)| Plan::One { group, span_id })
        }
        Stored::Broadcast(broadcast) => {
            check_expiry(call_id, spec)?;
            match &spec.target {
                Target::Broadcast { branches } => every_branch(call_id, branches, spec.collect),
                Target::Group {
                    branch: Branch::Group(named),
                    group,
                    span_id,
                } => {
                    let branch = Branch::Group(named.clone());
                    if spec.collect.is_some() {
                        return Err(QueueCallError::CollectOnBranch { call_id });
                    }
                    if named != group {
                        return Err(QueueCallError::BranchOfOtherGroup {
                            call_id,
                            branch,
                            group: group.clone(),
                        });
                    }
                    if !broadcast.has_branch(&branch) {
                        return Err(QueueCallError::NoSuchBranch { call_id, branch });
                    }
                    Ok(Plan::Branch {
                        branch,
                        group: group.clone(),
                        span_id: *span_id,
                    })
                }
                Target::Group {
                    branch: Branch::Unicast,
                    ..
                } => Err(QueueCallError::UnicastTarget { call_id }),
                Target::Unassigned { .. } => Err(QueueCallError::UnassignedTarget { call_id }),
            }
        }
    }
}

fn every_branch(
    call_id: CallId,
    branches: &[BranchTarget],
    collect: Option<CollectRule>,
) -> Result<Plan, QueueCallError> {
    let rule = collect.ok_or(QueueCallError::NoCollect { call_id })?;
    if branches.is_empty() {
        return Err(QueueCallError::NoGroups { call_id });
    }
    for (index, branch) in branches.iter().enumerate() {
        if branches
            .get(..index)
            .is_some_and(|earlier| earlier.iter().any(|other| other.group == branch.group))
        {
            return Err(QueueCallError::RepeatedGroup {
                call_id,
                group: branch.group.clone(),
            });
        }
    }
    if let CollectRule::Quorum(quorum) = rule
        && usize::try_from(quorum.get()).map_or(true, |quorum| quorum > branches.len())
    {
        return Err(QueueCallError::QuorumAboveBranches {
            call_id,
            quorum: quorum.get(),
            branches: branches.len(),
        });
    }
    Ok(Plan::Every {
        branches: branches.to_vec(),
        rule,
    })
}

pub(super) fn check_expiry(call_id: CallId, spec: &DispatchSpec) -> Result<(), QueueCallError> {
    if let Some(prefer) = &spec.prefer {
        prefer
            .check_wait()
            .map_err(|source| QueueCallError::PreferenceWait { call_id, source })?;
    }
    check_time_range(spec.queue_expires_at).map_err(|beyond| {
        QueueCallError::QueueExpiryBeyondRange {
            call_id,
            queue_expires_at: beyond.at,
        }
    })
}

/// The queue a dispatch puts a unicast call in, or why the dispatch cannot apply to one.
fn unicast_group(
    call_id: CallId,
    spec: &DispatchSpec,
) -> Result<(QueueGroup, SpanId), QueueCallError> {
    if spec.collect.is_some() {
        return Err(QueueCallError::Collect { call_id });
    }
    check_expiry(call_id, spec)?;
    match &spec.target {
        Target::Group {
            branch: Branch::Unicast,
            group,
            span_id,
        } => Ok((QueueGroup::Group(group.clone()), *span_id)),
        Target::Group { branch, .. } => Err(QueueCallError::BroadcastBranch {
            call_id,
            branch: branch.clone(),
        }),
        Target::Broadcast { .. } => Err(QueueCallError::BroadcastTarget { call_id }),
        Target::Unassigned { span_id, .. } => Ok((QueueGroup::Unassigned, *span_id)),
    }
}

fn invocation(
    stored: &StoredCall,
    attempt_ref: &AttemptRef,
    attempt: &AttemptRecord,
) -> Invocation {
    let admitted = stored.admitted();
    let snapshot = stored.snapshot();
    let record = &admitted.record;
    Invocation {
        attempt_ref: attempt_ref.clone(),
        op: admitted.op.clone(),
        revision: snapshot.revision,
        exchange_pattern: snapshot.exchange_pattern,
        deadline: stored.deadline(),
        idempotency_key: snapshot.idempotency_key.clone(),
        payload: Bytes::from(record.request.clone()),
        metadata: Bytes::from(record.metadata.clone()),
        forward: Bytes::from(record.forward.clone()),
        forwarded_token: stored.forwarded_token().cloned(),
        trace: record.trace.clone().unwrap_or_default(),
        lease_expires_at: attempt.lease_expires_at,
        tenant: record.tenant.clone(),
        declared_errors: record
            .policy
            .as_ref()
            .map_or_default(|policy| policy.errors.clone()),
        progress_interval: snapshot.progress_interval,
        attempt_deadline: snapshot
            .attempt_timeout
            .and_then(|timeout| due_after(attempt.claimed_at, timeout)),
        attempt_span_id: attempt.span_id,
        encrypt_payloads: record
            .policy
            .as_ref()
            .is_some_and(|policy| policy.encrypt_payloads),
    }
}

#[cfg(test)]
#[path = "calls_test.rs"]
mod calls_test;
