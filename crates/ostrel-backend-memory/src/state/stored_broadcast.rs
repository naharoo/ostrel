use std::collections::BTreeSet;
use std::time::Duration;

use ostrel_backend::types::{
    AttemptRecord, BranchTarget, CallMove, CallRecord, CallState, CallSummary, CancelMark,
    CancelResult, CollectRule, Completion, DecidedOutcome, DedupTerms, LedTo, Made, Moved, NewCall,
    Next, QueueGroup, RecordEffect, SpanId, StoredResult, is_sampled, sampled_trace_id,
};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, ExchangePattern, Executed, Outcome, OutcomeCode, Progress,
};
use ostrel_values::Ts;

use super::call_effects::CallEffects;
use super::call_snapshot::CallSnapshot;
use super::dedup::{RecordKey, Settlement};
use super::outcomes::{ReportedResult, call_executed, for_call, of_code};
use super::queues::QueuedInvocation;
use super::stored::Seen;
use super::stored_call::{AttemptEnd, AttemptStop, Renewal, Renewed, StoredCall, Waited};
use super::time::retained_until;

/// A call whose policy dispatches to every group: before its dispatch it is one call that waits and is failed as
/// a unicast call is, and from it one branch per group, each of which every rule of a unicast call applies to
/// with its own state, attempts, retries, redeliveries and outcome. The call's own state, its decided outcome and
/// its completion follow from the branches by the counting rule of its Collect Policy, applied in the step that
/// ends the branch that decides it.
#[derive(Debug)]
pub(crate) struct StoredBroadcast {
    admitted: NewCall,
    deadline: Ts,
    snapshot: CallSnapshot,
    phase: Phase,
}

#[derive(Debug)]
enum Phase {
    /// Not dispatched yet: admitted, waiting or backing off with no branch.
    Head(Box<StoredCall>),
    Dispatched(Box<Dispatched>),
}

#[derive(Debug)]
struct Dispatched {
    call_id: CallId,
    op: OpId,
    exchange_pattern: ExchangePattern,
    admitted_at: Ts,
    deadline: Ts,
    retention: Duration,
    dedup: Option<(ostrel_backend::types::DedupSpec, DedupTerms)>,
    /// The call's record without what the branches and the decision make of it.
    base: CallRecord,
    rule: CollectRule,
    branches: Vec<StoredCall>,
    cancel: Option<CancelMark>,
    decided: Option<Decided>,
    deadline_applied: bool,
    completed: Option<Done>,
    /// The report most recently made by any branch, which a branch's end keeps.
    progress: Option<Progress>,
}

/// The call-level outcome fixed by the Collect Policy, with the branch results at that moment, and what they
/// count against the cache limit of the Dedup Record.
#[derive(Debug, Clone)]
struct Decided {
    outcome: Outcome,
    results: Vec<BranchResult>,
    size: u64,
}

#[derive(Debug)]
struct Done {
    at: Ts,
    expires_at: Option<Ts>,
    result: Option<StoredResult>,
}

/// The call's state and how many of its branches had ended when a transition began: a branch that ends without
/// changing the call's state is still a change its watchers read.
#[derive(Debug, Clone, Copy)]
struct Before {
    state: CallState,
    ended: usize,
    decided: bool,
}

/// What a transition of the call makes of its branches and of the call itself.
#[derive(Debug, Default)]
struct Effects {
    branches: Vec<(Branch, CallEffects)>,
    call: CallEffects,
}

impl Effects {
    fn branch(&mut self, branch: &Branch, mut effects: CallEffects) {
        effects.changed = None;
        effects.deadline_handled = false;
        if effects != CallEffects::default() {
            self.branches.push((branch.clone(), effects));
        }
    }

    fn into_effects(self) -> CallEffects {
        CallEffects {
            branches: self.branches,
            ..self.call
        }
    }
}

impl StoredBroadcast {
    pub(crate) fn new(
        admitted: NewCall,
        snapshot: CallSnapshot,
        deadline: Ts,
        now: Ts,
    ) -> Self {
        let head = StoredCall::new(admitted.clone(), snapshot.clone(), deadline, now);
        Self {
            deadline,
            admitted: NewCall {
                forwarded_token: None,
                ..admitted
            },
            snapshot,
            phase: Phase::Head(Box::new(head)),
        }
    }

    pub(crate) fn deadline(&self) -> Ts {
        self.deadline
    }

    pub(crate) fn admitted(&self) -> &NewCall {
        &self.admitted
    }

    pub(crate) fn snapshot(&self) -> &CallSnapshot {
        &self.snapshot
    }

    pub(crate) fn state(&self) -> CallState {
        match &self.phase {
            Phase::Head(head) => head.state(),
            Phase::Dispatched(dispatched) => dispatched.state(),
        }
    }

    pub(crate) fn summary(&self) -> CallSummary {
        match &self.phase {
            Phase::Head(head) => head.summary(),
            Phase::Dispatched(dispatched) => CallSummary {
                call_id: dispatched.call_id,
                op: dispatched.op.clone(),
                state: dispatched.state(),
                tenant: self.admitted.record.tenant.clone(),
                scope: self.admitted.record.scope.clone(),
                client_id: self.admitted.record.client_id.clone(),
                admitted_at: dispatched.admitted_at,
                deadline: dispatched.deadline,
                outcome: dispatched.outcome(),
            },
        }
    }

    pub(crate) fn record(&self) -> CallRecord {
        match &self.phase {
            Phase::Head(head) => head.record(),
            Phase::Dispatched(dispatched) => dispatched.record(),
        }
    }

    pub(crate) fn observe(&self) -> Seen {
        match &self.phase {
            Phase::Head(head) => Seen::One(head.observe()),
            Phase::Dispatched(dispatched) => Seen::Many {
                state: dispatched.state(),
                branches: dispatched
                    .branches
                    .iter()
                    .map(StoredCall::observe)
                    .collect(),
            },
        }
    }

    pub(crate) fn moved_since(&self, before: &Seen) -> Moved {
        match &self.phase {
            Phase::Head(head) => match before {
                Seen::One(observed) => head.moved_since(observed),
                Seen::Many { .. } => self.standing_move(),
            },
            Phase::Dispatched(dispatched) => dispatched.moved_since(before),
        }
    }

    /// What a request reports that found its transition made already: nothing moved.
    pub(crate) fn standing_move(&self) -> Moved {
        match &self.phase {
            Phase::Head(head) => head.replayed_move(),
            Phase::Dispatched(dispatched) => dispatched.standing_move(),
        }
    }

    pub(crate) fn dedup_settlement(&self) -> Option<Settlement> {
        match &self.phase {
            Phase::Head(head) => head.dedup_settlement(),
            Phase::Dispatched(dispatched) => {
                let done = dispatched.completed.as_ref()?;
                dispatched.settlement(done.at)
            }
        }
    }

    pub(crate) fn is_expired(&self, now: Ts) -> bool {
        match &self.phase {
            Phase::Head(head) => head.is_expired(now),
            Phase::Dispatched(dispatched) => dispatched
                .completed
                .as_ref()
                .and_then(|done| done.expires_at)
                .is_some_and(|expires_at| expires_at <= now),
        }
    }

    pub(crate) fn result(&self) -> Option<StoredResult> {
        match &self.phase {
            Phase::Head(head) => head.result(),
            Phase::Dispatched(dispatched) => dispatched
                .completed
                .as_ref()
                .and_then(|done| done.result.clone()),
        }
    }

    /// The results of the branches as they stand: none before the dispatch.
    pub(crate) fn branch_results(&self, excluded: &BTreeSet<String>) -> Vec<BranchResult> {
        match &self.phase {
            Phase::Head(_) => Vec::new(),
            Phase::Dispatched(dispatched) => dispatched.branch_results(excluded),
        }
    }

    pub(crate) fn drop_result(&mut self) -> bool {
        match &mut self.phase {
            Phase::Head(head) => head.drop_result(),
            Phase::Dispatched(dispatched) => dispatched
                .completed
                .as_mut()
                .is_some_and(|done| done.result.take().is_some()),
        }
    }

    /// The call that holds the branch `branch`, if the call was dispatched.
    pub(crate) fn branch(&self, branch: &Branch) -> Option<&StoredCall> {
        match &self.phase {
            Phase::Head(_) => None,
            Phase::Dispatched(dispatched) => dispatched
                .branches
                .iter()
                .find(|stored| stored.branch() == branch),
        }
    }

    pub(crate) fn branch_mut(&mut self, branch: &Branch) -> Option<&mut StoredCall> {
        match &mut self.phase {
            Phase::Head(_) => None,
            Phase::Dispatched(dispatched) => dispatched
                .branches
                .iter_mut()
                .find(|stored| stored.branch() == branch),
        }
    }

    pub(crate) fn has_branch(&self, branch: &Branch) -> bool {
        self.branch(branch).is_some()
    }

    /// Whether the undispatched call, or the branch of a dispatched one, backs off for a retry that is not due
    /// at `now`.
    pub(crate) fn retry_is_pending(&mut self, branch: &Branch, now: Ts) -> bool {
        match &self.phase {
            Phase::Head(head) => head.retry_is_pending(now),
            Phase::Dispatched(_) => self
                .branch_mut(branch)
                .is_some_and(|stored| stored.retry_is_pending(now)),
        }
    }

    /// Whether the call has not been dispatched and takes a dispatch of `attempt`.
    pub(crate) fn accepts_dispatch_of(&self, attempt: AttemptNumber) -> bool {
        match &self.phase {
            Phase::Head(head) => head.accepts_dispatch_of(attempt),
            Phase::Dispatched(_) => false,
        }
    }

    /// Dispatches one branch to each group: the call leaves its head, whose record it keeps.
    pub(crate) fn dispatch(
        &mut self,
        targets: &[BranchTarget],
        rule: CollectRule,
        attempt: AttemptNumber,
        queue_expires_at: Ts,
        now: Ts,
    ) -> Vec<QueuedInvocation> {
        let Phase::Head(head) = &self.phase else {
            return Vec::new();
        };
        let forwarded_token = head.forwarded_token().cloned();
        let mut base = head.record();
        base.state = CallState::Queued;
        base.collect = Some(rule);
        base.branches = Vec::new();
        let mut invocations = Vec::new();
        let head_retries = head.scheduled_retries();
        let branches = targets
            .iter()
            .enumerate()
            .map(|(index, target)| {
                let group = &target.group;
                let mut branch = StoredCall::new_branch(
                    NewCall {
                        forwarded_token: forwarded_token.clone(),
                        ..self.admitted.clone()
                    },
                    self.snapshot.clone(),
                    Branch::Group(group.clone()),
                    attempt.get() - 1,
                    self.deadline,
                    base.admitted_at,
                );
                if index == 0 {
                    branch.keep_scheduled_retries(head_retries.clone());
                }
                invocations.push(branch.queue(
                    attempt,
                    QueueGroup::Group(group.clone()),
                    queue_expires_at,
                    target.span_id,
                    now,
                ));
                branch
            })
            .collect();
        self.phase = Phase::Dispatched(Box::new(Dispatched {
            call_id: self.admitted.call_id,
            op: self.admitted.op.clone(),
            exchange_pattern: self.snapshot.exchange_pattern,
            admitted_at: base.admitted_at,
            deadline: self.deadline,
            retention: self.snapshot.result_retention,
            dedup: self.admitted.dedup.zip(self.snapshot.dedup),
            base,
            rule,
            branches,
            cancel: None,
            decided: None,
            deadline_applied: false,
            completed: None,
            progress: None,
        }));
        invocations
    }

    /// Queues the next attempt of a branch in `BACKOFF`, whose current attempt it is.
    pub(crate) fn dispatch_branch(
        &mut self,
        branch: &Branch,
        attempt: AttemptNumber,
        group: GroupName,
        queue_expires_at: Ts,
        span_id: SpanId,
        now: Ts,
    ) -> Option<QueuedInvocation> {
        let Phase::Dispatched(dispatched) = &mut self.phase else {
            return None;
        };
        if dispatched.decided.is_some() {
            return None;
        }
        let stored = dispatched
            .branches
            .iter_mut()
            .find(|stored| stored.branch() == branch)
            .filter(|stored| stored.accepts_dispatch_of(attempt))?;
        Some(stored.queue(
            attempt,
            QueueGroup::Group(group),
            queue_expires_at,
            span_id,
            now,
        ))
    }

    pub(crate) fn wait(&mut self, until: Ts, due: Ts) -> Waited {
        match &mut self.phase {
            Phase::Head(head) => head.wait(until, due),
            Phase::Dispatched(_) => Waited::Replayed,
        }
    }

    pub(crate) fn expire_wait(&mut self, next: &Next, now: Ts) -> Option<CallEffects> {
        match &mut self.phase {
            Phase::Head(head) => head.expire_wait(next, now),
            Phase::Dispatched(_) => None,
        }
    }

    /// Fails the call's unclaimed attempt before the call was dispatched; a dispatched call fails branch by
    /// branch.
    pub(crate) fn fail_unclaimed(
        &mut self,
        attempt: AttemptNumber,
        source: &Outcome,
        next: &Next,
        now: Ts,
    ) -> Option<CallEffects> {
        match &mut self.phase {
            Phase::Head(head) => head.fail_unclaimed(attempt, source, next, now),
            Phase::Dispatched(_) => None,
        }
    }

    pub(crate) fn fail_branch(
        &mut self,
        branch: &Branch,
        attempt: AttemptNumber,
        source: &Outcome,
        next: &Next,
        now: Ts,
    ) -> Option<CallEffects> {
        self.in_branch(branch, now, |stored| {
            stored
                .fail_unclaimed(attempt, source, next, now)
                .map(|effects| ((), effects))
        })
        .map(|((), effects)| effects)
    }

    pub(crate) fn expire_queued(
        &mut self,
        attempt_ref: &AttemptRef,
        source: &Outcome,
        next: &Next,
        now: Ts,
    ) -> Option<CallEffects> {
        self.in_branch(&attempt_ref.branch, now, |stored| {
            stored
                .expire_queued(attempt_ref, source, next, now)
                .map(|effects| ((), effects))
        })
        .map(|((), effects)| effects)
    }

    pub(crate) fn end_attempt(
        &mut self,
        attempt_ref: &AttemptRef,
        end: &AttemptEnd,
        next: &Next,
        now: Ts,
    ) -> Option<CallEffects> {
        self.in_branch(&attempt_ref.branch, now, |stored| {
            stored
                .end_attempt(attempt_ref, end, next, now)
                .map(|effects| ((), effects))
        })
        .map(|((), effects)| effects)
    }

    pub(crate) fn stop_attempt(
        &mut self,
        attempt_ref: &AttemptRef,
        stop: &AttemptStop,
        now: Ts,
    ) -> Option<CallEffects> {
        self.in_branch(&attempt_ref.branch, now, |stored| {
            stored
                .stop_attempt(attempt_ref, stop, now)
                .map(|effects| ((), effects))
        })
        .map(|((), effects)| effects)
    }

    pub(crate) fn renew(
        &mut self,
        attempt_ref: &AttemptRef,
        renewal: &Renewal,
        holds: &dyn Fn(&AttemptRecord) -> bool,
        now: Ts,
    ) -> Renewed {
        let Phase::Dispatched(dispatched) = &mut self.phase else {
            return Renewed::Gone;
        };
        let (renewed, recorded) = dispatched
            .branches
            .iter_mut()
            .find(|stored| stored.branch() == &attempt_ref.branch)
            .map_or((Renewed::Gone, None), |stored| {
                let renewed = stored.renew(attempt_ref, renewal, holds, now);
                let recorded = matches!(renewed, Renewed::Live { reported: true, .. })
                    .then(|| stored.recorded_progress())
                    .flatten();
                (renewed, recorded)
            });
        if recorded.is_some() {
            dispatched.progress = recorded;
        }
        renewed
    }

    pub(crate) fn complete_result(
        &mut self,
        attempt_ref: &AttemptRef,
        reported: ReportedResult,
        next: &Next,
        now: Ts,
    ) -> (Completion, CallEffects) {
        let Phase::Dispatched(dispatched) = &mut self.phase else {
            return (Completion::Gone, CallEffects::default());
        };
        dispatched.complete_result(attempt_ref, reported, next, now)
    }

    pub(crate) fn cancel(&mut self, mark: CancelMark, now: Ts) -> (CancelResult, CallEffects) {
        match &mut self.phase {
            Phase::Head(head) => head.cancel(mark, now),
            Phase::Dispatched(dispatched) => dispatched.cancel(&mark, now),
        }
    }

    /// Applies the call deadline: before the dispatch the call ends `INCOMPLETE` with no branch; after it every
    /// branch that is not terminal ends or stops with `DEADLINE_EXCEEDED`, and the call is decided at once. A
    /// Broadcast never ends with a bare `DEADLINE_EXCEEDED`.
    pub(crate) fn at_deadline(&mut self, now: Ts) -> Option<CallEffects> {
        match &mut self.phase {
            Phase::Head(head) => {
                if head.state() == CallState::Completed {
                    return None;
                }
                Some(
                    head.complete_unclaimed(&of_code(OutcomeCode::Incomplete), now)
                        .1,
                )
            }
            Phase::Dispatched(dispatched) => dispatched.at_deadline(now),
        }
    }

    fn in_branch<R>(
        &mut self,
        branch: &Branch,
        now: Ts,
        apply: impl FnOnce(&mut StoredCall) -> Option<(R, CallEffects)>,
    ) -> Option<(R, CallEffects)> {
        let Phase::Dispatched(dispatched) = &mut self.phase else {
            return None;
        };
        dispatched.in_branch(branch, now, apply)
    }
}

impl Dispatched {
    fn state(&self) -> CallState {
        let states = || self.branches.iter().map(StoredCall::state);
        if states().all(CallState::is_terminal) {
            CallState::Completed
        } else if states().any(|state| state == CallState::Running) {
            CallState::Running
        } else if states().any(|state| state == CallState::Queued) {
            CallState::Queued
        } else {
            CallState::Backoff
        }
    }

    fn outcome(&self) -> Option<Outcome> {
        self.completed.as_ref()?;
        self.decided.as_ref().map(|decided| decided.outcome.clone())
    }

    fn record(&self) -> CallRecord {
        CallRecord {
            state: self.state(),
            cancel: self.cancel.clone(),
            collect: Some(self.rule),
            branches: self
                .branches
                .iter()
                .map(StoredCall::branch_record)
                .collect(),
            decided_outcome: self.decided.as_ref().map(|decided| DecidedOutcome {
                outcome: decided.outcome.clone(),
                branches: decided.results.clone(),
            }),
            progress: self.progress.clone(),
            outcome: self.outcome(),
            expires_at: self.completed.as_ref().and_then(|done| done.expires_at),
            ..self.base.clone()
        }
    }

    /// Before the decision the branches that are terminal, each with its own outcome and the response of its
    /// winning result; from the decision on the snapshot it fixed.
    fn branch_results(&self, excluded: &BTreeSet<String>) -> Vec<BranchResult> {
        if let Some(decided) = &self.decided {
            return decided
                .results
                .iter()
                .filter(|result| !excluded.contains(&result.group))
                .cloned()
                .collect();
        }
        self.branches
            .iter()
            .filter(|stored| stored.state().is_terminal())
            .filter(|stored| !excluded.contains(&stored.branch().to_string()))
            .map(|stored| BranchResult {
                group: stored.branch().to_string(),
                outcome: stored.branch_outcome().cloned(),
                payload: stored.winning_result().0,
            })
            .collect()
    }

    /// What a transition starts from, to tell what it changed.
    fn before(&self) -> Before {
        Before {
            state: self.state(),
            ended: self.ended_branches(),
            decided: self.decided.is_some(),
        }
    }

    /// How many branches have ended.
    fn ended_branches(&self) -> usize {
        self.branches
            .iter()
            .filter(|stored| stored.state().is_terminal())
            .count()
    }

    /// A move of this Broadcast from `left` to `entered`, which names whose call it is.
    fn call_move(&self, left: CallState, entered: CallState, outcome: Option<Outcome>) -> CallMove {
        CallMove {
            led_to: LedTo::Nothing,
            sampled: is_sampled(self.base.init.trace.as_ref()),
            trace_id: sampled_trace_id(self.base.init.trace.as_ref()),
            op: self.op.clone(),
            exchange_pattern: self.exchange_pattern,
            admitted_at: self.admitted_at,
            left,
            entered,
            outcome,
        }
    }

    fn standing_move(&self) -> Moved {
        let state = self.state();
        Moved {
            made: Made::Replay,
            call: self.call_move(state, state, self.outcome()),
            attempts: Vec::new(),
        }
    }

    fn moved_since(&self, before: &Seen) -> Moved {
        let (left, observed) = match before {
            Seen::One(observed) => (observed.state(), &[][..]),
            Seen::Many { state, branches } => (*state, branches.as_slice()),
        };
        let branch_moves: Vec<Moved> = self
            .branches
            .iter()
            .zip(observed)
            .map(|(stored, before)| stored.moved_since(before))
            .collect();
        let led_to = branch_moves
            .iter()
            .map(|moved| &moved.call.led_to)
            .find(|led_to| **led_to != LedTo::Nothing)
            .cloned()
            .unwrap_or(LedTo::Nothing);
        Moved {
            made: Made::New,
            call: CallMove {
                led_to,
                ..self.call_move(left, self.state(), self.outcome())
            },
            attempts: branch_moves
                .into_iter()
                .flat_map(|moved| moved.attempts)
                .collect(),
        }
    }

    /// What completing the call at `completed_at` does to the Dedup Record it claimed.
    fn settlement(&self, completed_at: Ts) -> Option<Settlement> {
        let (spec, terms) = self.dedup.as_ref()?;
        let decided = self.decided.as_ref()?;
        Some(Settlement {
            key: RecordKey::of(&self.op, spec),
            call_id: self.call_id,
            effect: RecordEffect::of(&decided.outcome, decided.size, terms),
            expires_at: terms
                .expiry(self.admitted_at, completed_at)
                .unwrap_or(completed_at),
        })
    }

    fn in_branch<R>(
        &mut self,
        branch: &Branch,
        now: Ts,
        apply: impl FnOnce(&mut StoredCall) -> Option<(R, CallEffects)>,
    ) -> Option<(R, CallEffects)> {
        let before = self.before();
        let stored = self
            .branches
            .iter_mut()
            .find(|stored| stored.branch() == branch)?;
        let (value, effects) = apply(stored)?;
        let mut acc = Effects::default();
        acc.branch(branch, effects);
        self.settle(before, now, &mut acc);
        Some((value, acc.into_effects()))
    }

    fn complete_result(
        &mut self,
        attempt_ref: &AttemptRef,
        reported: ReportedResult,
        next: &Next,
        now: Ts,
    ) -> (Completion, CallEffects) {
        let before_seen = Seen::Many {
            state: self.state(),
            branches: self.branches.iter().map(StoredCall::observe).collect(),
        };
        let ended_before = self.ended_branches();
        let Some(stored) = self
            .branches
            .iter_mut()
            .find(|stored| stored.branch() == &attempt_ref.branch)
        else {
            return (Completion::Gone, CallEffects::default());
        };
        let (completion, effects) = stored.complete_result(attempt_ref, reported, next, now);
        let Completion::Accepted { is_final, moved } = completion else {
            return (completion, CallEffects::default());
        };
        if moved.made == Made::Replay {
            let standing = self.standing_move();
            let moved = Moved {
                attempts: moved.attempts,
                call: CallMove {
                    led_to: moved.call.led_to,
                    ..standing.call
                },
                ..standing
            };
            return (Completion::Accepted { is_final, moved }, effects);
        }
        let before = Before {
            state: match &before_seen {
                Seen::One(observed) => observed.state(),
                Seen::Many { state, .. } => *state,
            },
            ended: ended_before,
            decided: self.decided.is_some(),
        };
        let mut acc = Effects::default();
        acc.branch(&attempt_ref.branch, effects);
        self.settle(before, now, &mut acc);
        let moved = self.moved_since(&before_seen);
        (Completion::Accepted { is_final, moved }, acc.into_effects())
    }

    fn cancel(&mut self, mark: &CancelMark, now: Ts) -> (CancelResult, CallEffects) {
        let call_id = self.call_id;
        if let Some(decided) = &self.decided {
            return (
                CancelResult::Finished {
                    call_id,
                    outcome: decided.outcome.clone(),
                    moved: self.standing_move(),
                },
                CallEffects::default(),
            );
        }
        let before_seen = Seen::Many {
            state: self.state(),
            branches: self.branches.iter().map(StoredCall::observe).collect(),
        };
        let before = self.before();
        self.cancel = Some(mark.clone());
        let mut acc = Effects::default();
        for stored in &mut self.branches {
            if stored.state().is_terminal() {
                continue;
            }
            let branch = stored.branch().clone();
            let (_, effects) = stored.cancel(mark.clone(), now);
            acc.branch(&branch, effects);
        }
        self.decide(OutcomeCode::Cancelled);
        self.finish(before, now, &mut acc);
        let moved = self.moved_since(&before_seen);
        let result = match self.outcome() {
            Some(outcome) => CancelResult::Finished {
                call_id,
                outcome,
                moved,
            },
            None => CancelResult::Stopping { call_id, moved },
        };
        (result, acc.into_effects())
    }

    fn at_deadline(&mut self, now: Ts) -> Option<CallEffects> {
        if self.deadline_applied || self.completed.is_some() {
            return None;
        }
        self.deadline_applied = true;
        let before = self.before();
        let mut acc = Effects::default();
        for stored in &mut self.branches {
            if stored.state().is_terminal() {
                continue;
            }
            let branch = stored.branch().clone();
            let effects = if stored.has_live_attempt() {
                stored.stop_at_deadline(now)
            } else {
                Some(
                    stored
                        .complete_unclaimed(&of_code(OutcomeCode::DeadlineExceeded), now)
                        .1,
                )
            };
            if let Some(effects) = effects {
                acc.branch(&branch, effects);
            }
        }
        if self.decided.is_none() {
            self.decide(OutcomeCode::Incomplete);
        }
        self.finish(before, now, &mut acc);
        acc.call.deadline_handled = true;
        Some(acc.into_effects())
    }

    /// The decision the Collect Policy reaches from the branches' ends so far, if it has reached one.
    fn decision(&self) -> Option<OutcomeCode> {
        let total = self.branches.len();
        let terminal = self
            .branches
            .iter()
            .filter(|stored| stored.state().is_terminal())
            .count();
        let ok = self
            .branches
            .iter()
            .filter(|stored| {
                stored
                    .branch_outcome()
                    .is_some_and(|outcome| outcome.code() == OutcomeCode::Ok)
            })
            .count();
        match self.rule {
            CollectRule::All => (terminal == total).then_some(if ok == total {
                OutcomeCode::Ok
            } else {
                OutcomeCode::Incomplete
            }),
            CollectRule::FirstOk => {
                if ok >= 1 {
                    Some(OutcomeCode::Ok)
                } else {
                    (terminal == total).then_some(OutcomeCode::Incomplete)
                }
            }
            CollectRule::Quorum(votes) => {
                let needed = usize::try_from(votes.get()).unwrap_or(usize::MAX);
                if ok >= needed {
                    Some(OutcomeCode::Ok)
                } else {
                    (ok + (total - terminal) < needed).then_some(OutcomeCode::Incomplete)
                }
            }
        }
    }

    /// Decides the call if the branches' ends so far reach the Collect Policy's decision, cancelling the
    /// branches that are left, and completes it once every branch is terminal.
    fn settle(&mut self, before: Before, now: Ts, acc: &mut Effects) {
        if self.decided.is_none()
            && let Some(code) = self.decision()
        {
            for stored in &mut self.branches {
                if !stored.state().is_terminal() {
                    let branch = stored.branch().clone();
                    let effects = stored.stop_for_collect(now);
                    acc.branch(&branch, effects);
                }
            }
            self.decide(code);
        }
        self.finish(before, now, acc);
    }

    /// Fixes the call's outcome with the branch results as they stand: a branch that is terminal by its outcome,
    /// one that is stopping by the outcome it takes when its attempts end.
    fn decide(&mut self, code: OutcomeCode) {
        let rows: Vec<(String, Outcome, Vec<u8>, u64)> = self
            .branches
            .iter()
            .map(|stored| {
                let outcome = stored
                    .branch_outcome()
                    .or_else(|| stored.pending_outcome())
                    .cloned()
                    .unwrap_or_default();
                let (payload, size) = stored.winning_result();
                (stored.branch().to_string(), outcome, payload, size)
            })
            .collect();
        let attempts = rows.iter().map(|(_, outcome, _, _)| outcome.attempts).sum();
        let executed = if rows
            .iter()
            .any(|(_, outcome, _, _)| outcome.executed() == Executed::Yes)
        {
            Executed::Yes
        } else {
            call_executed(
                false,
                rows.iter().map(|(_, outcome, _, _)| outcome.executed()),
            )
        };
        let size = rows.iter().map(|(_, _, _, size)| size).sum();
        self.decided = Some(Decided {
            outcome: for_call(&of_code(code), self.call_id, attempts, executed),
            results: rows
                .into_iter()
                .map(|(group, outcome, payload, _)| BranchResult {
                    group,
                    outcome: Some(outcome),
                    payload,
                })
                .collect(),
            size,
        });
    }

    /// Completes the call once its last branch is terminal, else reports its state if it changed.
    fn finish(&mut self, before: Before, now: Ts, acc: &mut Effects) {
        let state = self.state();
        if state == CallState::Completed && self.completed.is_none() {
            if self.decided.is_none() {
                self.decide(OutcomeCode::Incomplete);
            }
            let result = self.decided.as_ref().map(|decided| StoredResult {
                outcome: Some(decided.outcome.clone()),
                payload: Vec::new(),
                branches: decided.results.clone(),
            });
            self.base.forwarded_token = None;
            self.completed = Some(Done {
                at: now,
                expires_at: None,
                result,
            });
            let expires_at = self.expiry_after_completion(now);
            if let Some(done) = self.completed.as_mut() {
                done.expires_at = expires_at;
            }
            acc.call.changed = Some(CallState::Completed);
        } else if state != before.state
            || self.ended_branches() > before.ended
            || (self.decided.is_some() && !before.decided)
        {
            acc.call.changed = Some(state);
        }
    }

    /// When the completed call expires: once it has kept its result for its result retention, and no sooner than
    /// the Dedup Record it keeps.
    fn expiry_after_completion(&self, now: Ts) -> Option<Ts> {
        let retained = retained_until(now, self.retention);
        match self.settlement(now) {
            Some(Settlement {
                effect: RecordEffect::Complete { .. },
                expires_at,
                ..
            }) => retained.map(|retained| retained.max(expires_at)),
            Some(Settlement {
                effect: RecordEffect::Release,
                ..
            })
            | None => retained,
        }
    }
}

#[cfg(test)]
#[path = "stored_broadcast_test.rs"]
mod stored_broadcast_test;
