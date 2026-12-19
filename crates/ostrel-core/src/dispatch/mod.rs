//! The dispatch of a call: the group its invocation goes to, the queue it waits in, and how its attempt ends
//! when no responder can take it.

mod broadcast;
pub mod dispatchable_call;
pub mod group_selection;
mod local_dispatch;
pub mod pre_claim;
pub mod queue_expiry;
pub mod retry_timers;
mod waiters;
mod waiting;

use std::time::Duration;

use ostrel_backend::types::{
    CallRecord, CallState, ClaimId, DispatchSpec, DispatchedClaim, ExpiryId, ExpiryKind, GroupInfo,
    LocalClaim, Next, Resolve, ResolveReason, ResolveTarget, Target, Transition,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_config::HousekeepingConfig;
use ostrel_gateway_proto::identifiers::{Branch, CallId, GroupName, OpId, OpIdError};
use ostrel_values::{NodeId, Ts};

pub use self::dispatchable_call::{DispatchPlan, DispatchableCall, NotDispatchable};
pub use self::group_selection::{GroupDraw, GroupSelection, GroupSelectionError, LocalityWeight};
use self::local_dispatch::{LocalDispatch, LocalStep};
pub use self::pre_claim::PreClaimOutcome;
pub use self::queue_expiry::{QueueExpiry, QueueExpiryError, Reselection, expire_unclaimed};
use self::retry_timers::RetryTimers;
pub use self::waiters::{WAITER_CAP, Waiters};
use crate::attempt_end::next_after;
use crate::local_seats::LocalSeats;
use crate::metrics::Metrics;
use crate::node_clock::{NodeClock, instant_after};
use crate::retry_decision::BackoffDraw;
use crate::span_id_draw::SpanIdDraw;

/// How many times the combined dispatch and claim is sent for one call while its answer keeps being lost.
const COMBINED_STEP_SENDS: u32 = 3;

/// What the dispatch of a call's attempt did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dispatched {
    /// The invocation of the attempt waits in the group's queue until the instant.
    Queued {
        group: GroupName,
        queue_expires_at: Ts,
    },
    /// The attempt was queued and claimed for a registration of this node in one Backend step, and its
    /// invocation was handed to the Session of that registration.
    Claimed { group: GroupName },
    /// No responder could take the attempt, which ended with its pre-claim outcome.
    Failed(PreClaimOutcome),
    /// No responder could take the attempt, and its call waits for the retry its policy asks for.
    Retried(PreClaimOutcome),
    /// No group is usable and the call waits for a responder until the instant.
    Waiting { until: Ts },
    /// A Broadcast: one branch per group of its membership snapshot, whose invocations wait in their groups'
    /// queues until the instant.
    Broadcast {
        groups: Vec<GroupName>,
        queue_expires_at: Ts,
    },
    /// No group is usable and the invocation waits in a queue any group allowed to claim it may claim from,
    /// until the instant.
    QueuedUnassigned { queue_expires_at: Ts },
    /// The call has moved on — dispatched, cancelled or finished elsewhere. Nothing changed.
    Stale,
}

/// Why a call's attempt was not dispatched. The call keeps its `Dispatch` watchdog entry in every case, so no
/// dispatch is forgotten; what running the algorithm again achieves differs per error.
#[derive(Debug, thiserror::Error)]
pub enum DispatchError {
    /// The call's record does not describe a call any node can dispatch, so no later run succeeds: the call
    /// ends at its deadline.
    #[error(transparent)]
    NotDispatchable(#[from] NotDispatchable),
    /// Backend time, as this node reads it, leaves no room for the queue expiry. A node whose clock is inside
    /// the range dispatches the call.
    #[error("the queue expiry of call {call_id} is beyond the largest instant Backend time holds")]
    QueueExpiryUnrepresentable { call_id: CallId },
    /// The Backend did not take the transition; a reaper on any node finishes the dispatch, and the caller
    /// simply keeps waiting.
    #[error(transparent)]
    Backend(#[from] BackendError),
}

/// The dispatch of a node: it selects the group of a call and enqueues the invocation of its attempt there.
pub struct Dispatcher<'a> {
    backend: &'a dyn Backend,
    clock: &'a NodeClock,
    node: NodeId,
    claim_grace: Duration,
    locality: LocalityWeight,
    recheck_interval: Duration,
    draw: GroupDraw<'a>,
    backoff: BackoffDraw<'a>,
    span_ids: SpanIdDraw<'a>,
    waiters: Option<&'a Waiters>,
    retries: RetryTimers,
    local: Option<LocalDispatch<'a>>,
    metrics: Option<&'a Metrics>,
}

impl<'a> Dispatcher<'a> {
    /// The clock this node's waits are made on.
    pub(crate) fn local_clock(&self) -> &'a dyn ostrel_backend::Clock {
        let clock: &'a NodeClock = self.clock;
        clock.local()
    }

    pub fn new(
        backend: &'a dyn Backend,
        clock: &'a NodeClock,
        node: NodeId,
        housekeeping: &HousekeepingConfig,
        draw: GroupDraw<'a>,
    ) -> Self {
        Self {
            backend,
            clock,
            node,
            claim_grace: housekeeping.claim_grace.as_duration(),
            locality: LocalityWeight::new(housekeeping.local_group_weight),
            recheck_interval: housekeeping.wait_recheck_interval.as_duration(),
            draw,
            backoff: BackoffDraw::UNIFORM,
            span_ids: SpanIdDraw::RANDOM,
            waiters: None,
            retries: RetryTimers::disconnected(),
            local: None,
            metrics: None,
        }
    }

    /// Dispatches a call to a group one of `seats` serves with the combined dispatch-and-claim step, claiming
    /// the attempt for that seat's registration under a lease of `lease_ttl`.
    #[must_use]
    pub fn dispatching_locally(self, seats: &'a LocalSeats, lease_ttl: Duration) -> Self {
        Self {
            local: Some(LocalDispatch { seats, lease_ttl }),
            ..self
        }
    }

    /// Counts each dispatch to a group in `metrics`, as local or remote.
    #[must_use]
    pub fn counting_in(self, metrics: &'a Metrics) -> Self {
        Self {
            metrics: Some(metrics),
            ..self
        }
    }

    /// Hands the retries this dispatcher's transitions schedule to `retries`, which a node's timers serve.
    #[must_use]
    pub fn arming_retries_on(self, retries: RetryTimers) -> Self {
        Self { retries, ..self }
    }

    /// The timers the retries of this dispatcher's node are armed on, which its reapers follow.
    pub fn retries(&self) -> &RetryTimers {
        &self.retries
    }

    /// Draws the jitter of the backoff of every retry this dispatcher schedules from `backoff`, which is the
    /// uniform draw unless a node says otherwise.
    #[must_use]
    pub fn backing_off_by(self, backoff: BackoffDraw<'a>) -> Self {
        Self { backoff, ..self }
    }

    /// Draws the ids of the spans of the attempts this dispatcher creates from `span_ids`, which is the random
    /// draw unless a node says otherwise.
    #[must_use]
    pub fn drawing_span_ids_by(self, span_ids: SpanIdDraw<'a>) -> Self {
        Self { span_ids, ..self }
    }

    /// The draw of the ids of the spans of the attempts of this dispatcher's node, which its reapers follow.
    pub fn span_ids(&self) -> SpanIdDraw<'a> {
        self.span_ids
    }

    /// What the reapers of this dispatcher's node select a group again with: its group draw and its claim grace.
    pub fn reselection(&self) -> Reselection<'_> {
        Reselection::new(&self.draw, self.claim_grace, self.node)
    }

    /// The draw of the backoff of the retries of this dispatcher's node, which its reapers follow.
    pub fn backoff(&self) -> BackoffDraw<'a> {
        self.backoff
    }

    /// Enqueues the invocation of the call's attempt in the group that was selected, or ends the attempt with
    /// the pre-claim outcome of a membership that cannot take it.
    ///
    /// The group is drawn with the locality weight of this node: this is the dispatch of the admission and of
    /// the waiting calls' dispatcher, whose node is the one whose seats the call may be steered to.
    pub async fn dispatch(&self, call: &DispatchableCall) -> Result<Dispatched, DispatchError> {
        self.dispatching(call, self.locality).await
    }

    /// `dispatch` for a call another node admitted or one that was dispatched before: a retry, a reaper's
    /// dispatch. Its group is drawn without the locality weight, whose groups are those of the admitting node
    /// and not of the node that happens to run the reaper.
    pub async fn redispatch(&self, call: &DispatchableCall) -> Result<Dispatched, DispatchError> {
        self.dispatching(call, LocalityWeight::OFF).await
    }

    async fn dispatching(
        &self,
        call: &DispatchableCall,
        locality: LocalityWeight,
    ) -> Result<Dispatched, DispatchError> {
        let members = self.backend.members(call.op(), &self.node).await?;
        let dispatched = self.dispatch_on(call, &members, locality).await?;
        self.recheck_held(call, dispatched).await
    }

    /// `dispatch` on a membership the caller already read, so that the group it chose is the group that is used.
    async fn dispatch_on(
        &self,
        call: &DispatchableCall,
        members: &[GroupInfo],
        locality: LocalityWeight,
    ) -> Result<Dispatched, DispatchError> {
        if let DispatchPlan::Broadcast(rule) = call.plan() {
            return self.dispatch_broadcast(call, *rule, members).await;
        }
        let Some(selected) =
            call.selection()
                .select_weighted(members, call.group_limits(), &self.draw, locality)
        else {
            return self.no_group_usable(call).await;
        };
        let group = selected.group.clone();
        let Some(queue_expires_at) = self.queue_expires_at(call, selected)? else {
            return self.fail(call, PreClaimOutcome::Overloaded).await;
        };
        let spec = DispatchSpec {
            prefer: call.prefer().cloned(),
            target: Target::Group {
                branch: call.branch(),
                group: group.clone(),
                span_id: self.span_ids.draw(),
            },
            attempt: call.attempt(),
            queue_expires_at,
            avoid_session: call.avoid_session().cloned(),
            collect: None,
        };
        let transition = match self.local_step(call, &group) {
            Some(step) => {
                let claimed = self
                    .send_combined_step(&call.call_id(), spec, &step.claim)
                    .await?;
                match claimed {
                    DispatchedClaim::Claimed { invocation, .. } => {
                        step.hand_over(call, invocation);
                        if let Some(metrics) = self.metrics {
                            metrics.dispatched_locally(call.op());
                        }
                        return Ok(Dispatched::Claimed { group });
                    }
                    DispatchedClaim::Dispatched {
                        transition,
                        because,
                    } => {
                        tracing::debug!(call_id = %call.call_id(), ?because, "the call was dispatched and not claimed at once");
                        transition
                    }
                }
            }
            None => self.backend.dispatch(&call.call_id(), spec).await?,
        };
        match transition {
            Transition::Applied(_) => {
                if let Some(metrics) = self.metrics {
                    metrics.dispatched_remotely(call.op());
                }
                Ok(Dispatched::Queued {
                    group,
                    queue_expires_at,
                })
            }
            Transition::Stale => Ok(Dispatched::Stale),
        }
    }

    /// The seat of this node the call's attempt may be claimed for as it is dispatched to `group`, with room
    /// for it: only a unicast call is, and only where a seat that serves its op in that group can take it. A
    /// waiting call is not: the combined step claims only an admitted call, and would hold a seat's credit for a
    /// step bound to degrade.
    fn local_step(&self, call: &DispatchableCall, group: &GroupName) -> Option<LocalStep> {
        let local = self.local?;
        if !matches!(call.plan(), DispatchPlan::Unicast) || call.is_waiting() {
            return None;
        }
        local.step_for(call.op(), group, self.node)
    }

    /// The combined step, sent again with the same claim id while its answer is lost: the Backend repeats the
    /// answer of a claimed step, and the claim a lost answer left would otherwise belong to no Responder.
    async fn send_combined_step(
        &self,
        call_id: &CallId,
        spec: DispatchSpec,
        claim: &LocalClaim,
    ) -> Result<DispatchedClaim, BackendError> {
        let mut sends = 1;
        loop {
            match self
                .backend
                .dispatch_and_claim(call_id, spec.clone(), claim.clone())
                .await
            {
                Err(BackendError::Ambiguous { .. }) if sends < COMBINED_STEP_SENDS => sends += 1,
                answer => return answer,
            }
        }
    }

    /// The `Dispatch` watchdog: dispatches a call whose admitting node died or stalled before it did, so that
    /// no call stays `ADMITTED`. The entry is acknowledged only when the call has moved on, because the
    /// transition out of `ADMITTED` removes the entry itself.
    pub async fn dispatch_due(
        &self,
        entry: &ExpiryId,
        claim_id: &ClaimId,
        call_id: CallId,
    ) -> Result<Dispatched, DispatchError> {
        let Some(record) = self.backend.call(&call_id).await? else {
            return self.acknowledge(entry, claim_id).await;
        };
        if record.state != CallState::Admitted {
            return self.acknowledge(entry, claim_id).await;
        }
        let call = DispatchableCall::of_record(call_id, &record)?;
        self.redispatch(&call).await
    }

    /// The `RetryDue` reaper: dispatches the attempt of `branch` a retry waited for, to that branch's group.
    pub async fn retry_due(
        &self,
        entry: &ExpiryId,
        claim_id: &ClaimId,
        call_id: CallId,
        branch: &Branch,
    ) -> Result<Dispatched, DispatchError> {
        match self.backing_off_call(call_id, branch).await? {
            Some(call) => self.redispatch(&call).await,
            None => self.acknowledge_retry(entry, claim_id).await,
        }
    }

    /// The call whose `branch` backs off for a retry, as the record says; none where the call is gone or its
    /// branch has moved on.
    async fn backing_off_call(
        &self,
        call_id: CallId,
        branch: &Branch,
    ) -> Result<Option<DispatchableCall>, DispatchError> {
        let Some(record) = self.backend.call(&call_id).await? else {
            return Ok(None);
        };
        let backing_off = record
            .branches
            .iter()
            .find(|candidate| candidate.branch == *branch)
            .is_some_and(|candidate| candidate.state == CallState::Backoff);
        if !backing_off {
            return Ok(None);
        }
        Ok(Some(DispatchableCall::of_branch(call_id, &record, branch)?))
    }

    /// Ends the attempt with its pre-claim outcome, which the retry rule of the call's policy may turn into a
    /// retry. At or past the deadline nothing is sent, as only the deadline handling decides then. The failure
    /// names the attempt it is for, and the Backend answers stale when the call has moved on from it, so a
    /// party that read the call before another acted and sends after it changes nothing.
    async fn fail(
        &self,
        call: &DispatchableCall,
        outcome: PreClaimOutcome,
    ) -> Result<Dispatched, DispatchError> {
        if self.backend_now(call)? >= call.deadline() {
            return Ok(Dispatched::Stale);
        }
        let next = if call.retries_allowed() {
            let Some(record) = self.backend.call(&call.call_id()).await? else {
                return Ok(Dispatched::Stale);
            };
            next_after(
                &record,
                &call.branch(),
                call.attempt(),
                &outcome.outcome(),
                self.backend.now().await?,
                &self.backoff,
            )
        } else {
            Next::Final
        };
        let retried = matches!(next, Next::RetryAt(_));
        let target = match call.plan() {
            DispatchPlan::Branch(group) => ResolveTarget::Branch {
                call_id: call.call_id(),
                branch: Branch::Group(group.clone()),
                attempt: call.attempt(),
            },
            DispatchPlan::Unicast | DispatchPlan::Broadcast(_) => ResolveTarget::Unclaimed {
                call_id: call.call_id(),
                attempt: call.attempt(),
            },
        };
        let failed = Resolve {
            reason: ResolveReason::Fail {
                outcome: outcome.outcome(),
            },
            target,
            next,
        };
        let transition = self.backend.resolve(failed.clone()).await?;
        self.retries
            .after_resolve(&failed, &transition, call.log_trace());
        match transition {
            Transition::Applied(_) if retried => Ok(Dispatched::Retried(outcome)),
            Transition::Applied(_) => Ok(Dispatched::Failed(outcome)),
            Transition::Stale => Ok(Dispatched::Stale),
        }
    }

    async fn acknowledge_retry(
        &self,
        entry: &ExpiryId,
        claim_id: &ClaimId,
    ) -> Result<Dispatched, DispatchError> {
        self.backend
            .ack_expired(ExpiryKind::RetryDue, claim_id, std::slice::from_ref(entry))
            .await?;
        Ok(Dispatched::Stale)
    }

    async fn acknowledge(
        &self,
        entry: &ExpiryId,
        claim_id: &ClaimId,
    ) -> Result<Dispatched, DispatchError> {
        self.backend
            .ack_expired(ExpiryKind::Dispatch, claim_id, std::slice::from_ref(entry))
            .await?;
        Ok(Dispatched::Stale)
    }

    /// Backend time as this node reads it, for a call whose dispatch cannot go on where it is out of range.
    pub(super) fn backend_now(&self, call: &DispatchableCall) -> Result<Ts, DispatchError> {
        self.clock.backend_now().map_err(|_out_of_range| {
            DispatchError::QueueExpiryUnrepresentable {
                call_id: call.call_id(),
            }
        })
    }

    /// When an unclaimed invocation leaves its queue: never before the call's wait for a responder is over, and
    /// otherwise a claim grace from now, because advertised credits are approximate, counted from the end of the wait of an
    /// instance preference, during which a Responder that does not match cannot claim it. A group that advertises
    /// none ends the attempt `OVERLOADED` at once, and none is returned, when the attempt may not wait: a call
    /// that asked for no wait, and every retry. A call that asked to wait is queued for the grace even when its
    /// wait is over.
    fn queue_expires_at(
        &self,
        call: &DispatchableCall,
        selected: &GroupInfo,
    ) -> Result<Option<Ts>, DispatchError> {
        let now = self.backend_now(call)?;
        if selected.advertised_credits == 0 && !call.waits() {
            return Ok(None);
        }
        let hidden_for = call
            .prefer()
            .map_or(Duration::ZERO, |preference| preference.wait);
        let claimable_until = instant_after(now, self.claim_grace.saturating_add(hidden_for))
            .ok_or(DispatchError::QueueExpiryUnrepresentable {
                call_id: call.call_id(),
            })?;
        Ok(Some(call.wait_until().max(claimable_until)))
    }
}

fn op_of(record: &CallRecord) -> Result<OpId, OpIdError> {
    record.init.op_id.parse()
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
