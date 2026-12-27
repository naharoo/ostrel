//! A call that finds no usable group: it waits for a responder where its policy lets it, and the reaper of its
//! `Wait` entry and the registration of a responder end the wait.

use std::num::NonZeroU32;

use ostrel_backend::types::{
    CallFilter, CallRecord, CallState, ClaimId, DispatchSpec, ExpiryId, ExpiryKind, GroupInfo,
    Next, Page, Resolve, ResolveReason, ResolveTarget, StateFilter, Target, Transition,
};
use ostrel_gateway_proto::identifiers::{Branch, CallId, OpId};
use ostrel_gateway_proto::ostrel::Delivery;
use ostrel_values::Ts;

use super::group_selection::{GroupSelection, LocalityWeight};
use super::{
    DispatchError, DispatchPlan, DispatchableCall, Dispatched, Dispatcher, PreClaimOutcome,
};
use crate::attempt_end::next_after;
use crate::call_log::LogTrace;
use crate::node_clock::instant_after;

/// How many waiting calls of one op a registration reads at a time.
const WAITING_PAGE: u32 = 100;

/// How many pages of waiting calls one wake of one op reads: a thousand calls.
const WAKE_PAGES: usize = 10;

fn first_page() -> Page {
    Page {
        after: None,
        limit: NonZeroU32::new(WAITING_PAGE).unwrap_or(NonZeroU32::MIN),
    }
}

impl Dispatcher<'_> {
    /// What a call does when its op has no group it can go to: a call that already waits goes on waiting, as only
    /// the end of its wait, which the Backend checks against its own time, ends it; otherwise it ends its attempt
    /// `NO_RESPONDERS` where its wait is over or it never waits, waits queued for any group it is allowed to go to where it is delivered
    /// at least once, and else waits for a responder until the end of its wait.
    pub(super) async fn no_group_usable(
        &self,
        call: &DispatchableCall,
    ) -> Result<Dispatched, DispatchError> {
        if call.is_waiting() {
            return Ok(Dispatched::Waiting {
                until: call.wait_until(),
            });
        }
        let now = self.backend_now(call)?;
        if !call.waits() || now >= call.wait_until() {
            return self.fail(call, PreClaimOutcome::NoResponders).await;
        }
        let Some(record) = self.backend.call(&call.call_id()).await? else {
            return Ok(Dispatched::Stale);
        };
        if delivered_at_least_once(&record) && !matches!(call.plan(), DispatchPlan::Broadcast(_)) {
            self.queue_for_any_group(call).await
        } else {
            self.wait(call, now, !delivered_at_least_once(&record))
                .await
        }
    }

    async fn queue_for_any_group(
        &self,
        call: &DispatchableCall,
    ) -> Result<Dispatched, DispatchError> {
        let queue_expires_at = call.wait_until();
        let target = match call.selection() {
            GroupSelection::Targeted(group) => Target::Group {
                branch: Branch::Unicast,
                group: group.clone(),
                span_id: self.span_ids.draw(),
            },
            GroupSelection::Any => Target::Unassigned {
                allowed_groups: None,
                span_id: self.span_ids.draw(),
            },
            GroupSelection::Preferred(groups) => Target::Unassigned {
                allowed_groups: Some(groups.clone()),
                span_id: self.span_ids.draw(),
            },
        };
        let spec = DispatchSpec {
            prefer: call.prefer().cloned(),
            target,
            attempt: call.attempt(),
            queue_expires_at,
            avoid_session: call.avoid_session().cloned(),
            collect: None,
        };
        match self.backend.dispatch(&call.call_id(), spec).await? {
            Transition::Applied(_) => Ok(Dispatched::QueuedUnassigned { queue_expires_at }),
            Transition::Stale => Ok(Dispatched::Stale),
        }
    }

    /// Makes the call wait, with its `Wait` entry due at the next check, and never after the end of the wait: a
    /// recheck interval from now, or, where this node holds a waiter for a call whose wait is node-driven
    /// (`leased`), the two intervals its liveness lease lasts, which the waiter renews.
    async fn wait(
        &self,
        call: &DispatchableCall,
        now: Ts,
        leased: bool,
    ) -> Result<Dispatched, DispatchError> {
        let until = call.wait_until();
        let place = self.reserve_waiter(call);
        let lease = if place.is_some() && leased {
            self.recheck_interval.saturating_mul(2)
        } else {
            self.recheck_interval
        };
        let recheck_at = instant_after(now, lease).map_or(until, |at| at.min(until));
        match self
            .backend
            .wait_one(&call.call_id(), until, Some(recheck_at))
            .await?
        {
            Transition::Applied(_) => {
                if let Some(place) = place {
                    place.hold(call, until, leased);
                }
                Ok(Dispatched::Waiting { until })
            }
            Transition::Stale => Ok(Dispatched::Stale),
        }
    }

    /// The `Wait` reaper: dispatches a waiting call once a group is usable, reschedules it while its wait lasts
    /// and ends it `NO_RESPONDERS` where it is over. At the deadline the deadline decides, so the entry is only
    /// acknowledged.
    pub async fn wait_due(
        &self,
        entry: &ExpiryId,
        claim_id: &ClaimId,
        call_id: CallId,
    ) -> Result<Dispatched, DispatchError> {
        let record = self.backend.call(&call_id).await?;
        let Some(record) = record.filter(|record| record.state == CallState::Waiting) else {
            return self.acknowledge_wait(entry, claim_id).await;
        };
        let now = self.backend.now().await?;
        if now >= record.deadline {
            return self.acknowledge_wait(entry, claim_id).await;
        }
        let call = DispatchableCall::of_record(call_id, &record)?;
        let members = self.backend.members(call.op(), &self.node).await?;
        let until = call.wait_until();
        if self.has_usable_group(&call, &members) {
            let dispatched = self
                .dispatch_on(&call, &members, LocalityWeight::OFF)
                .await?;
            if dispatched == Dispatched::Stale {
                return self
                    .keep_waiting_or_acknowledge(entry, claim_id, call_id, until, now)
                    .await;
            }
            return Ok(dispatched);
        }
        if now < until {
            return self.wait_again(call_id, until, now).await;
        }
        self.end_wait(&call, &record, now).await
    }

    /// Whether the call has a group to go to: any group with a live registration for a Broadcast, which goes
    /// to all of them, else the group its selection draws.
    pub(super) fn has_usable_group(&self, call: &DispatchableCall, members: &[GroupInfo]) -> bool {
        match call.plan() {
            DispatchPlan::Broadcast(_) => members.iter().any(|info| info.live_registrations > 0),
            DispatchPlan::Unicast | DispatchPlan::Branch(_) => call
                .selection()
                .select(members, call.group_limits(), &self.draw)
                .is_some(),
        }
    }

    /// A dispatch the Backend answered stale leaves the entry due: the call is scheduled again if it still
    /// waits, else the entry is acknowledged.
    async fn keep_waiting_or_acknowledge(
        &self,
        entry: &ExpiryId,
        claim_id: &ClaimId,
        call_id: CallId,
        until: Ts,
        now: Ts,
    ) -> Result<Dispatched, DispatchError> {
        let rescheduled = self.wait_again(call_id, until, now).await?;
        if rescheduled == Dispatched::Stale {
            return self.acknowledge_wait(entry, claim_id).await;
        }
        Ok(rescheduled)
    }

    async fn wait_again(
        &self,
        call_id: CallId,
        until: Ts,
        now: Ts,
    ) -> Result<Dispatched, DispatchError> {
        let recheck_at =
            instant_after(now, self.recheck_interval).map_or(until, |at| at.min(until));
        match self
            .backend
            .wait_one(&call_id, until, Some(recheck_at))
            .await?
        {
            Transition::Applied(_) => Ok(Dispatched::Waiting { until }),
            Transition::Stale => Ok(Dispatched::Stale),
        }
    }

    /// The wait is over: the attempt ends `NO_RESPONDERS`, which the retry rule of the call's policy may turn
    /// into a retry.
    async fn end_wait(
        &self,
        call: &DispatchableCall,
        record: &CallRecord,
        now: Ts,
    ) -> Result<Dispatched, DispatchError> {
        let outcome = PreClaimOutcome::NoResponders;
        let next = if call.retries_allowed() {
            next_after(
                record,
                &call.branch(),
                call.attempt(),
                &outcome.outcome(),
                now,
                &self.backoff,
            )
        } else {
            Next::Final
        };
        let retried = matches!(next, Next::RetryAt(_));
        let ended = Resolve {
            reason: ResolveReason::WaitExpired,
            target: ResolveTarget::Call(call.call_id()),
            next,
        };
        let transition = self.backend.resolve(ended.clone()).await?;
        self.retries
            .after_resolve(&ended, &transition, LogTrace::of_record(record));
        match transition {
            Transition::Applied(_) if retried => Ok(Dispatched::Retried(outcome)),
            Transition::Applied(_) => Ok(Dispatched::Failed(outcome)),
            Transition::Stale => Ok(Dispatched::Stale),
        }
    }

    /// Dispatches the calls waiting for a responder of `op`, which a registration for the op has just made
    /// possible, reading at most ten pages of them; the `Wait` reaper is the guarantee for the rest.
    /// A call that cannot be dispatched here, or that another node dispatched first, is left alone, and the
    /// calls after it are still dispatched.
    pub async fn dispatch_waiting(&self, op: &OpId) -> Result<Vec<Dispatched>, DispatchError> {
        let filter = CallFilter {
            op: Some(op.clone()),
            client_id: None,
            tenant: None,
            state: Some(StateFilter::Is(CallState::Waiting)),
            since: None,
        };
        let mut dispatched = Vec::new();
        let mut page = first_page();
        for _ in 0..WAKE_PAGES {
            let listed = self.backend.calls(filter.clone(), page.clone()).await?;
            for summary in &listed.items {
                match self.wake(summary.call_id).await {
                    Ok(Some(woken)) => dispatched.push(woken),
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(call_id = %summary.call_id, %error, "a waiting call was not dispatched; its reaper does");
                    }
                }
            }
            let Some(after) = listed.next else {
                return Ok(dispatched);
            };
            page.after = Some(after);
        }
        Ok(dispatched)
    }

    /// Dispatches one call a waiter holds on the membership its caller already read, unless the call is gone or
    /// no longer waits. The membership is not read again: a group that appears after the read is announced to
    /// the waiter, which the call keeps, or found by the next pass.
    pub(super) async fn wake_on(
        &self,
        call_id: CallId,
        members: &[GroupInfo],
    ) -> Result<Option<Dispatched>, DispatchError> {
        let Some(record) = self.backend.call(&call_id).await? else {
            return Ok(None);
        };
        if record.state != CallState::Waiting {
            return Ok(None);
        }
        let call = DispatchableCall::of_record(call_id, &record)?;
        self.dispatch_on(&call, members, self.locality)
            .await
            .map(Some)
    }

    /// Dispatches one call a listing found waiting, unless it is gone or no longer waits.
    pub(super) async fn wake(&self, call_id: CallId) -> Result<Option<Dispatched>, DispatchError> {
        let Some(record) = self.backend.call(&call_id).await? else {
            return Ok(None);
        };
        if record.state != CallState::Waiting {
            return Ok(None);
        }
        let call = DispatchableCall::of_record(call_id, &record)?;
        self.dispatch(&call).await.map(Some)
    }

    async fn acknowledge_wait(
        &self,
        entry: &ExpiryId,
        claim_id: &ClaimId,
    ) -> Result<Dispatched, DispatchError> {
        self.backend
            .ack_expired(ExpiryKind::Wait, claim_id, std::slice::from_ref(entry))
            .await?;
        Ok(Dispatched::Stale)
    }
}

fn delivered_at_least_once(record: &CallRecord) -> bool {
    record
        .init
        .policy
        .as_ref()
        .is_some_and(|snapshot| snapshot.delivery == i32::from(Delivery::AtLeastOnce))
}

#[cfg(test)]
#[path = "waiting_test.rs"]
mod waiting_test;
